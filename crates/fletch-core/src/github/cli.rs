//! The GitHub CLI's login as the app's GitHub connection.
//!
//! A user who is signed in to `gh` can connect with that login instead of the
//! app's own device flow. The token is `gh auth token`'s answer: read on the
//! host, held only in the in-process registry (`super::client`), never written
//! to the secret store — `gh` stays its owner, so a `gh auth login` or
//! `gh auth logout` in a terminal is picked up by the next [`sync`].
//!
//! Which source is in use is a setting ([`SOURCE_SETTING`]) mirrored in-process
//! ([`preferred`]), so the status probe — reached with no DB handle — can
//! tell. The two sources are exclusive: choosing the CLI drops the stored
//! token, and a device-flow sign-in turns the preference off.

use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::Duration;

use parking_lot::Mutex;
use rusqlite::Connection;

use super::client::{self, TokenSource};
use crate::error::Result;

/// `settings` key naming where the GitHub token comes from. [`SOURCE_CLI`]
/// means the GitHub CLI's login; anything else is the secret store.
pub const SOURCE_SETTING: &str = "github_token_source";
pub const SOURCE_CLI: &str = "cli";

/// Fletch talks to github.com only (`client::API_BASE`), so a `gh` signed in
/// to an enterprise host alone is not a login it can use.
const HOSTNAME: &str = "github.com";

/// `gh auth token` reads a config file and the keychain. Generous, so it only
/// trips on a `gh` that hangs.
const TIMEOUT: Duration = Duration::from_secs(10);

/// The in-process mirror of [`SOURCE_SETTING`]. A lock rather than an atomic:
/// [`apply`] holds it from reading the choice to writing the token, so a
/// connection change — which records its choice first and sets its token
/// after — is never undone by a sync that read the old choice.
static PREFERRED: Mutex<bool> = Mutex::new(false);

/// Whether a [`SOURCE_SETTING`] value selects the CLI's login.
pub fn parse_preferred(setting: Option<&str>) -> bool {
    setting == Some(SOURCE_CLI)
}

/// Whether the CLI's login is the chosen source.
pub fn preferred() -> bool {
    *PREFERRED.lock()
}

/// Seed the in-process mirror of [`SOURCE_SETTING`] — boot's half of
/// [`choose`].
pub fn set_preferred(on: bool) {
    *PREFERRED.lock() = on;
}

/// Record the user's choice of source: the setting boot reads, and its mirror.
pub fn choose(conn: &Connection, on: bool) -> Result<()> {
    crate::database::set_setting(conn, SOURCE_SETTING, if on { SOURCE_CLI } else { "" })?;
    set_preferred(on);
    Ok(())
}

/// What asking `gh` for its token came to.
#[derive(Debug, PartialEq, Eq)]
pub enum Login {
    Token(String),
    /// No `gh` on this machine, or it has no login for [`HOSTNAME`].
    SignedOut,
    /// `gh` could not be asked (it would not start, or hung). Says nothing
    /// about the login, so nothing may be concluded from it.
    Unknown,
}

/// Ask the GitHub CLI for its login's token.
pub async fn login() -> Login {
    let home = dirs::home_dir().unwrap_or_else(|| PathBuf::from("/"));
    match crate::bin_resolve::resolve_bin("gh", &home) {
        Some(bin) => run(command(Path::new(&bin))).await,
        None => Login::SignedOut,
    }
}

fn command(gh: &Path) -> tokio::process::Command {
    let mut cmd = tokio::process::Command::new(gh);
    cmd.args(["auth", "token", "--hostname", HOSTNAME])
        .kill_on_drop(true)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    // `gh` finds its login through `GH_CONFIG_DIR`, `XDG_CONFIG_HOME` and
    // `GH_TOKEN`, which a Finder-launched app does not inherit.
    crate::bin_resolve::apply_login_shell_env(cmd.as_std_mut());
    cmd
}

async fn run(mut cmd: tokio::process::Command) -> Login {
    match tokio::time::timeout(TIMEOUT, cmd.output()).await {
        Ok(Ok(out)) if out.status.success() => {
            let token = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if token.is_empty() {
                Login::SignedOut
            } else {
                Login::Token(token)
            }
        }
        Ok(Ok(_)) => Login::SignedOut,
        Ok(Err(_)) | Err(_) => Login::Unknown,
    }
}

/// Bring the in-process token in line with the CLI's login, when that is the
/// chosen source: a token `gh` now answers with replaces the one held, and a
/// `gh` that has signed out leaves the app signed out too. Runs at boot and
/// ahead of every status probe, so the probe reports what `gh` says now.
///
/// A token supplied out-of-band (`TokenSource::Env`, `Credential`) or stored
/// by a sign-in is left alone.
pub async fn sync() {
    if !preferred() {
        return;
    }
    let found = login().await;
    apply(found);
}

fn apply(found: Login) {
    // Read after `gh` answered, and held until the token is written: a
    // sign-in or disconnect that landed meanwhile has already decided the
    // token, and one that lands now waits and then decides it. Either way it
    // wins.
    let chosen = PREFERRED.lock();
    if !*chosen || !matches!(client::token_source(), None | Some(TokenSource::Cli)) {
        return;
    }
    match found {
        Login::Token(token) => {
            if client::token().as_deref() != Some(token.as_str()) {
                client::set_token_from(Some(token), TokenSource::Cli);
            }
        }
        Login::SignedOut => {
            if client::token().is_some() {
                client::set_token(None);
            }
        }
        Login::Unknown => {}
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::PermissionsExt;

    /// An executable standing in for `gh`.
    fn fake_gh(dir: &Path, script: &str) -> PathBuf {
        let path = dir.join("gh");
        std::fs::write(&path, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755)).unwrap();
        path
    }

    /// Ask the executable at `gh`. No login shell is consulted: a test must
    /// not run the user's real one.
    async fn ask(gh: &Path) -> Login {
        run(crate::bin_resolve::with_login_shell_env(&[], || {
            command(gh)
        }))
        .await
    }

    async fn ask_script(script: &str) -> Login {
        let td = tempfile::tempdir().unwrap();
        ask(&fake_gh(td.path(), script)).await
    }

    #[tokio::test]
    async fn the_token_gh_prints_is_the_login() {
        assert_eq!(
            ask_script(r#"[ "$*" = "auth token --hostname github.com" ] && echo " gho_abc ""#)
                .await,
            Login::Token("gho_abc".into())
        );
    }

    #[tokio::test]
    async fn a_gh_with_no_login_is_signed_out() {
        assert_eq!(
            ask_script("echo 'no oauth token found' >&2; exit 1").await,
            Login::SignedOut
        );
        assert_eq!(ask_script("exit 0").await, Login::SignedOut);
    }

    #[tokio::test]
    async fn a_gh_that_will_not_start_says_nothing() {
        let td = tempfile::tempdir().unwrap();
        assert_eq!(ask(&td.path().join("missing")).await, Login::Unknown);
    }

    /// The registry follows `gh` only while the CLI is the chosen source, and
    /// never over a token that came from somewhere else.
    #[test]
    fn sync_follows_gh_only_for_its_own_token() {
        let _guard = client::test_token_lock();
        client::set_token(None);

        set_preferred(false);
        apply(Login::Token("gho_one".into()));
        assert_eq!(client::token(), None, "not chosen: nothing is taken");

        set_preferred(true);
        apply(Login::Token("gho_one".into()));
        assert_eq!(client::token(), Some("gho_one".into()));
        assert_eq!(client::token_source(), Some(TokenSource::Cli));

        // A fresh `gh auth login` replaces it; a `gh` that could not be asked
        // changes nothing; a signed-out `gh` signs the app out.
        apply(Login::Token("gho_two".into()));
        assert_eq!(client::token(), Some("gho_two".into()));
        apply(Login::Unknown);
        assert_eq!(client::token(), Some("gho_two".into()));
        apply(Login::SignedOut);
        assert_eq!(client::token(), None);

        // A stored or supplied token is not the CLI's to replace or clear.
        client::set_token(Some("stored".into()));
        apply(Login::Token("gho_three".into()));
        apply(Login::SignedOut);
        assert_eq!(client::token(), Some("stored".into()));
        assert_eq!(client::token_source(), Some(TokenSource::Store));

        set_preferred(false);
        client::set_token(None);
    }
}
