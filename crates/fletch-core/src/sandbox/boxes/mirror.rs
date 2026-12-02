//! The host-side bare mirror of each checkout in a box:
//! `<box>/mirrors/<checkout>.git`. Host git with the user's credentials never
//! runs in a checkout (docs/sandbox-foundation.md rule 4), so transport,
//! publish and checkpoint carry run over this copy of its objects.
//!
//! One mirror per checkout, borrowing the user's repository's objects through
//! alternates. Nothing in it is its own, so one left missing objects its refs
//! need is rebuilt from the guest ([`refresh`]).

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use fletch_box::Channel;
use parking_lot::Mutex;

use crate::error::{Error, Result};
use crate::git;

use super::registry::{BoxRegistry, RunningBox, MIRRORS_DIR};

/// A mirror fetch/push over vsock is local-fast; this is for a wedged guest.
const TIMEOUT: Duration = Duration::from_secs(60);

/// The mirror of `checkout`, named by its path under the box's `writable_root`.
pub fn mirror_dir(box_dir: &Path, writable_root: &Path, checkout: &Path) -> PathBuf {
    let name = super::flat_name(writable_root, checkout);
    box_dir.join(MIRRORS_DIR).join(format!("{name}.git"))
}

/// [`mirror_dir`] for `checkout` in `running`.
pub(super) fn mirror_of(running: &RunningBox, checkout: &Path) -> PathBuf {
    mirror_dir(&running.dir, &running.identity.writable_root, checkout)
}

/// Whether `checkout` lives in some box: the registered identity, if any
/// ([`super::box_holding`]).
pub fn box_of(checkout: &Path) -> Option<super::BoxIdentity> {
    super::box_holding(checkout)
}

/// The mirror to run transport over for `checkout`, refreshed from the guest
/// (booting the box if it is stopped), or `None` when `checkout` is a host
/// path. `source_repo` is the user's repository the alternates point at.
pub async fn for_transport(checkout: &Path, source_repo: &Path) -> Result<Option<PathBuf>> {
    let Some(identity) = box_of(checkout) else {
        return Ok(None);
    };
    let running = BoxRegistry::global()
        .running_or_start(&identity.agent_id)
        .await?;
    refresh_checkout(&running, checkout, Some(source_repo))
        .await
        .map(Some)
}

/// `<box>/sources.json`: each checkout provisioned into the box and the user's
/// repository it came from, so the stop ladder can refresh every mirror with
/// the right alternates and no database handle.
const SOURCES: &str = "sources.json";

/// Remember that `checkout` in the box was provisioned from `source_repo`.
pub fn record_source(box_dir: &Path, checkout: &Path, source_repo: &Path) -> Result<()> {
    let mut sources = read_sources(box_dir);
    sources.insert(
        checkout.to_string_lossy().into_owned(),
        source_repo.to_string_lossy().into_owned(),
    );
    std::fs::write(box_dir.join(SOURCES), serde_json::to_vec_pretty(&sources)?)?;
    Ok(())
}

fn read_sources(box_dir: &Path) -> std::collections::BTreeMap<String, String> {
    std::fs::read(box_dir.join(SOURCES))
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default()
}

/// `<box>/disposal.json`: what the fail-closed disposal read
/// (`git_state::check_for_disposal`) found in each checkout of the box when
/// it last stopped, so the auto-archive sweep can judge a sleeping box's
/// checkouts without booting it. The whole lifecycle: written by the stop
/// ladder, with no session attached, after everything that ran in the box
/// ([`record_disposal`]); deleted at the box's next start, before any setup
/// wait ([`forget_disposal`]); read only while the box is stopped
/// ([`disposal_at_stop`]). So it carries no timestamp: whenever it can be
/// read, it describes the checkouts as they are. Goes with the box dir on
/// discard.
const DISPOSAL: &str = "disposal.json";

/// One checkout's entry in [`DISPOSAL`].
#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct StoppedDisposal {
    clean_tree: bool,
    unpushed: u32,
}

/// Read every checkout of `running`, a box whose stop has begun, and write
/// [`DISPOSAL`]. A checkout whose read fails is left out, which the sweep
/// takes as "skip". Best-effort: a failure is logged, and the box stops
/// regardless (with no file, its agent is not archived).
pub(super) async fn record_disposal(running: &RunningBox) {
    let mut checks = std::collections::BTreeMap::new();
    for checkout in read_sources(&running.dir).into_keys() {
        let read = crate::git_state::check_for_disposal(Path::new(&checkout));
        // Passive too, so a read that escapes the scope fails instead of
        // booting the box being stopped.
        let read = super::executor::with_stopping(
            running.agent_id(),
            running.channel.clone(),
            crate::exec::passive(read),
        );
        match read.await {
            Ok(check) => {
                checks.insert(
                    checkout,
                    StoppedDisposal {
                        clean_tree: check.clean_tree,
                        unpushed: check.unpushed,
                    },
                );
            }
            Err(e) => tracing::info!(
                agent_id = running.agent_id(),
                checkout = %checkout,
                error = %e,
                "disposal read before stop failed; the checkout will not be auto-archived"
            ),
        }
    }
    let written = serde_json::to_vec_pretty(&checks)
        .map_err(Error::from)
        .and_then(|bytes| std::fs::write(running.dir.join(DISPOSAL), bytes).map_err(Error::from));
    if let Err(e) = written {
        tracing::warn!(agent_id = running.agent_id(), error = %e, "writing the disposal record failed");
    }
}

/// Delete [`DISPOSAL`] as the box in `box_dir` starts (`ensure_running`,
/// before any setup wait): from here on its checkouts can change, so the
/// record no longer describes them.
pub(super) fn forget_disposal(box_dir: &Path) -> std::io::Result<()> {
    match std::fs::remove_file(box_dir.join(DISPOSAL)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// What the stop ladder read in `checkout` when its box last stopped, or
/// `None` when `checkout` is in no box, its box is anything but stopped
/// (preparing to start counts as started: the record goes as it begins), or
/// nothing usable was recorded for it (no record, an unreadable one, a read
/// that failed).
pub fn disposal_at_stop(checkout: &Path) -> Option<crate::git_state::DisposalCheck> {
    let identity = box_of(checkout)?;
    if BoxRegistry::global().state(&identity.agent_id) != super::BoxPhase::Stopped {
        return None;
    }
    let box_dir = identity.box_dir().ok()?;
    let bytes = std::fs::read(box_dir.join(DISPOSAL)).ok()?;
    let mut checks: std::collections::BTreeMap<String, StoppedDisposal> =
        serde_json::from_slice(&bytes).ok()?;
    let check = checks.remove(&*checkout.to_string_lossy())?;
    Some(crate::git_state::DisposalCheck {
        clean_tree: check.clean_tree,
        unpushed: check.unpushed,
    })
}

/// [`refresh_running`] for an agent by id: a no-op for one with no running
/// box (another engine's, or a box that is stopped or being stopped: a stop
/// that keeps the box refreshes the mirror itself). Never boots one.
pub async fn refresh_agent(agent_id: &str) -> Result<()> {
    match BoxRegistry::global().running(agent_id) {
        Some(running) => refresh_running(&running).await,
        None => Ok(()),
    }
}

/// Refresh the mirror of every checkout of a running box, so a stopped box
/// still has its objects on the host. All at once, so a wedged guest costs
/// one timeout, not one per checkout; the error names each that failed.
pub async fn refresh_running(running: &RunningBox) -> Result<()> {
    let refreshes = read_sources(&running.dir)
        .into_iter()
        .map(|(checkout, source)| async move {
            refresh_checkout(running, Path::new(&checkout), Some(Path::new(&source))).await
        });
    let failures: Vec<String> = futures_util::future::join_all(refreshes)
        .await
        .into_iter()
        .filter_map(|refreshed| refreshed.err().map(detail))
        .collect();
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::Git(failures.join("; ")))
    }
}

/// [`refresh`] the mirror of `checkout` in `running`, and return it.
async fn refresh_checkout(
    running: &RunningBox,
    checkout: &Path,
    source_repo: Option<&Path>,
) -> Result<PathBuf> {
    let mirror = mirror_of(running, checkout);
    refresh(
        &mirror,
        &running.channel.git_ssh_command(),
        &running.git_url(checkout),
        source_repo,
    )
    .await
    .map_err(|e| {
        Error::Git(format!(
            "refreshing the box mirror of {} failed: {}",
            checkout.display(),
            detail(e)
        ))
    })?;
    Ok(mirror)
}

/// `e` without the prefix its `Display` adds, for wrapping in another error.
fn detail(e: Error) -> String {
    match e {
        Error::Git(message) => message,
        other => other.to_string(),
    }
}

/// Wait for `mirror` to be free of every other refresh, and hold it.
///
/// Every refresh of a mirror writes the same names there, so two at once fail
/// on each other's ref locks: a turn's refresh, which runs behind its send,
/// against the one a push opens with or a stop's. One lock per mirror path,
/// which outlives the box's VM. Held across a refresh's fetches and nothing
/// else — no boot, nothing routed into the guest — so a stop may wait for it
/// under the box's lifecycle lock.
pub(super) async fn lock(mirror: &Path) -> tokio::sync::OwnedMutexGuard<()> {
    static LOCKS: OnceLock<Mutex<HashMap<PathBuf, Arc<tokio::sync::Mutex<()>>>>> = OnceLock::new();
    let lock = LOCKS
        .get_or_init(Mutex::default)
        .lock()
        .entry(mirror.to_path_buf())
        .or_default()
        .clone();
    lock.lock_owned().await
}

/// What a refresh reads from the guest: branches, HEAD, and what transport
/// handed it ([`TRACKING_SYNC`]). Not the checkpoints, whose snapshots carry
/// untracked files: [`carry_out`] fetches the one a fork needs.
const REFRESHED: &[&str] = &[
    "+refs/heads/*:refs/heads/*",
    "+HEAD:refs/fletch/head",
    "+refs/remotes/origin/*:refs/remotes/origin/*",
    "+refs/pull/*:refs/pull/*",
];

/// Make `mirror` match the guest checkout at `url`, creating it on first use
/// with alternates to `source_repo`. One refresh of a mirror at a time
/// ([`lock`]). A mirror left missing objects its refs need is rebuilt; a
/// fetch that fails into a sound mirror just fails.
async fn refresh(
    mirror: &Path,
    ssh_command: &str,
    url: &str,
    source_repo: Option<&Path>,
) -> Result<()> {
    let _one_at_a_time = lock(mirror).await;
    ensure_mirror(mirror, source_repo).await?;
    let out = fetch(mirror, ssh_command, url).await?;
    if connected(mirror).await? {
        return if out.status.success() {
            Ok(())
        } else {
            Err(Error::Git(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ))
        };
    }
    tracing::warn!(
        mirror = %mirror.display(),
        "the box mirror is missing objects its refs need; rebuilding it from the guest"
    );
    rebuild(mirror, ssh_command, url, source_repo).await
}

/// Whether `mirror` has every object its refs need beyond what the user's
/// repository's own refs keep: the check git runs on what a fetch brings,
/// over every ref. It fails once that repository prunes a borrowed object.
async fn connected(mirror: &Path) -> Result<bool> {
    let mut cmd = crate::git_dist::command(mirror);
    cmd.args(["rev-list", "--objects", "--quiet", "--all", "--not"])
        .arg("--alternate-refs");
    Ok(output(&mut cmd, "mirror check").await?.status.success())
}

/// `git fetch` of [`REFRESHED`] into `mirror`. `Err` when it never ran or
/// timed out; a refusal by git is in the output's status.
async fn fetch(mirror: &Path, ssh_command: &str, url: &str) -> Result<std::process::Output> {
    let mut cmd = crate::git_dist::command(mirror);
    cmd.env("GIT_SSH_COMMAND", ssh_command);
    cmd.args(["fetch", "--quiet", "--prune", "--no-write-fetch-head", url])
        .args(REFRESHED);
    output(&mut cmd, "mirror fetch").await
}

/// Replace `mirror` with a fresh one fetched from the guest, swapped in only
/// once its fetch succeeded.
async fn rebuild(
    mirror: &Path,
    ssh_command: &str,
    url: &str,
    source_repo: Option<&Path>,
) -> Result<()> {
    let fresh = mirror.with_extension("rebuild");
    remove_dir(&fresh).await?;
    let rebuilt = async {
        ensure_mirror(&fresh, source_repo).await?;
        let out = fetch(&fresh, ssh_command, url).await?;
        if !out.status.success() {
            return Err(Error::Git(
                String::from_utf8_lossy(&out.stderr).trim().to_string(),
            ));
        }
        remove_dir(mirror).await?;
        Ok(tokio::fs::rename(&fresh, mirror).await?)
    }
    .await;
    if rebuilt.is_err() {
        let _ = remove_dir(&fresh).await;
    }
    rebuilt
}

/// `remove_dir_all` that accepts a missing `dir`.
async fn remove_dir(dir: &Path) -> std::io::Result<()> {
    match tokio::fs::remove_dir_all(dir).await {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Where [`carry_out`] puts a ref it fetched, one name per call. Outside
/// every namespace [`refresh`] fetches or prunes.
const CARRY_NS: &str = "refs/fletch-carry";

/// Fetch `refname` (a turn checkpoint) from `checkout` into its mirror under a name of this call's own, booting the box when it is
/// stopped, and return the mirror and that name. The caller drops the name
/// with [`drop_carried`], so the mirror keeps no checkpoint.
pub async fn carry_out(
    identity: &super::BoxIdentity,
    checkout: &Path,
    refname: &str,
) -> Result<(PathBuf, String)> {
    let running = BoxRegistry::global()
        .running_or_start(&identity.agent_id)
        .await?;
    let source = read_sources(&running.dir)
        .remove(&*checkout.to_string_lossy())
        .map(PathBuf::from);
    // Best effort: the carry itself needs only the checkpoint.
    if let Err(e) = refresh_checkout(&running, checkout, source.as_deref()).await {
        tracing::info!(error = %e, "mirror refresh before a checkpoint carry failed");
    }
    let mirror = mirror_of(&running, checkout);
    let carried = format!("{CARRY_NS}/{}", uuid::Uuid::new_v4());
    let mut cmd = crate::git_dist::command(&mirror);
    cmd.env("GIT_SSH_COMMAND", running.channel.git_ssh_command());
    cmd.args([
        "fetch",
        "--quiet",
        "--no-tags",
        "--no-write-fetch-head",
        &running.git_url(checkout),
        &format!("+{refname}:{carried}"),
    ]);
    let out = output(&mut cmd, "checkpoint fetch").await?;
    if !out.status.success() {
        return Err(Error::Git(format!(
            "fetching the checkpoint out of the box failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok((mirror, carried))
}

/// Delete `carried`, a name [`carry_out`] made, from `mirror`. Best-effort:
/// a leftover pins one snapshot until the box is discarded.
pub async fn drop_carried(mirror: &Path, carried: &str) {
    let mut cmd = crate::git_dist::command(mirror);
    cmd.args(["update-ref", "-d", carried]);
    match output(&mut cmd, "checkpoint ref delete").await {
        Ok(out) if out.status.success() => {}
        Ok(out) => tracing::debug!(
            carried,
            error = %String::from_utf8_lossy(&out.stderr).trim(),
            "dropping a carried checkpoint ref failed"
        ),
        Err(e) => tracing::debug!(carried, error = %e, "dropping a carried checkpoint ref failed"),
    }
}

/// Push `refspecs` from the host repository `from` into `checkout`, a
/// checkout in `identity`'s box, over its channel, booting the box when it is
/// stopped. `from` may be an agent's host checkout, so its config is checked
/// first as for any host git run there.
pub async fn push_into(
    identity: &super::BoxIdentity,
    checkout: &Path,
    from: &Path,
    refspecs: &[String],
) -> Result<()> {
    git::hardening::refuse_steerable_config(from).await?;
    let running = BoxRegistry::global()
        .running_or_start(&identity.agent_id)
        .await?;
    push(from, &running.channel, &running.git_url(checkout), refspecs).await
}

/// Make `sha` an object in the guest checkout: a commit the host made over
/// the mirror's objects (a signed copy on publish) that the guest must hold
/// before any ref there can name it. A no-op for a host checkout.
pub async fn export_commit(checkout: &Path, sha: &str) -> Result<()> {
    let Some(identity) = box_of(checkout) else {
        return Ok(());
    };
    let running = BoxRegistry::global()
        .running_or_start(&identity.agent_id)
        .await?;
    push(
        &mirror_of(&running, checkout),
        &running.channel,
        &running.git_url(checkout),
        &[format!("+{sha}:refs/fletch/exported")],
    )
    .await
}

/// The mirror's `refs/remotes/origin/*` made the guest checkout's, after a
/// transport fetch or push moved them (what `Transport` does in a host
/// checkout's own `.git`).
pub async fn push_tracking(mirror: &Path, checkout: &Path) -> Result<()> {
    let Some(identity) = box_of(checkout) else {
        return Ok(());
    };
    let running = BoxRegistry::global()
        .running_or_start(&identity.agent_id)
        .await?;
    let refspecs: Vec<String> = TRACKING_SYNC.iter().map(|s| s.to_string()).collect();
    push(
        mirror,
        &running.channel,
        &running.git_url(checkout),
        &refspecs,
    )
    .await
}

/// What [`push_tracking`] pushes. `origin/HEAD` is left out: in the guest it
/// is a symref to `origin/<default>` (provisioning sets it), while the mirror
/// has it at most as a plain ref, fetched from the guest by value and pruned
/// by the next transport fetch. Pruned into the guest, receive-pack deletes
/// through the symref, so `origin/main` went with it: every commit on the base
/// then read as unpublished, and a signed publish refused the base's merge
/// commits as foreign (GitHub commits those as noreply@github.com).
const TRACKING_SYNC: &[&str] = &[
    "--prune",
    "+refs/remotes/origin/*:refs/remotes/origin/*",
    "^refs/remotes/origin/HEAD",
    "+refs/pull/*:refs/pull/*",
];

/// `git push` from the host repository `from` into the guest at `url`.
async fn push(from: &Path, channel: &Arc<Channel>, url: &str, refspecs: &[String]) -> Result<()> {
    let mut cmd = crate::git_dist::command(from);
    cmd.env("GIT_SSH_COMMAND", channel.git_ssh_command());
    cmd.args(["push", "--quiet", url]).args(refspecs);
    let out = output(&mut cmd, "mirror push").await?;
    if !out.status.success() {
        return Err(Error::Git(format!(
            "pushing into the box failed: {}",
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    Ok(())
}

/// `git init --bare` once, with `objects/info/alternates` naming the user's
/// repository's store so a fetch moves only the agent's own objects.
async fn ensure_mirror(mirror: &Path, source_repo: Option<&Path>) -> Result<()> {
    if !mirror.join("HEAD").exists() {
        let mut cmd = crate::git_dist::bare_command();
        cmd.args(["init", "-q", "--bare", &mirror.to_string_lossy()]);
        let out = output(&mut cmd, "mirror init").await?;
        if !out.status.success() {
            return Err(Error::Git(format!(
                "creating the box mirror failed: {}",
                String::from_utf8_lossy(&out.stderr).trim()
            )));
        }
    }
    if let Some(source) = source_repo {
        let out = git::git_output(
            source,
            &["rev-parse", "--path-format=absolute", "--git-common-dir"],
        )
        .await?;
        if out.status.success() {
            let objects = Path::new(String::from_utf8_lossy(&out.stdout).trim()).join("objects");
            let alternates = mirror.join("objects/info/alternates");
            let line = format!("{}\n", objects.display());
            if std::fs::read_to_string(&alternates).ok().as_deref() != Some(&line) {
                std::fs::create_dir_all(alternates.parent().expect("objects/info"))?;
                std::fs::write(&alternates, line)?;
            }
        }
    }
    Ok(())
}

async fn output(cmd: &mut tokio::process::Command, what: &str) -> Result<std::process::Output> {
    cmd.kill_on_drop(true).stdin(std::process::Stdio::null());
    tokio::time::timeout(TIMEOUT, cmd.output())
        .await
        .map_err(|_| Error::Git(format!("{what} timed out after {}s", TIMEOUT.as_secs())))?
        .map_err(Error::from)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::git::testing::{bare, clone_elsewhere, commit_file, git, init_repo};

    #[cfg(unix)]
    /// A stand-in for the channel's ssh: serves the local repository a guest
    /// URL (`box:<path>`) names.
    fn local_ssh(dir: &Path) -> String {
        let ssh = dir.join("ssh.sh");
        std::fs::write(
            &ssh,
            "[ \"$1\" = -G ] && exit 1\n\
             for served; do :; done\n\
             eval \"exec git ${served#git-}\"\n",
        )
        .unwrap();
        format!("sh '{}'", ssh.display())
    }

    #[cfg(unix)]
    fn guest_url(guest: &Path) -> String {
        format!("box:{}", guest.display())
    }

    #[cfg(unix)]
    /// A user's repository, a guest checkout cloned from it, and the agent's
    /// commit on top there.
    fn provisioned(dir: &Path, name: &str) -> (PathBuf, PathBuf, String) {
        let source = dir.join(format!("{name}-source"));
        init_repo(&source);
        commit_file(&source, &format!("{name}.txt"));
        let guest = clone_elsewhere(dir, &source, &format!("{name}-guest"));
        let tip = commit_file(&guest, &format!("{name}-work.txt"));
        (source, guest, tip)
    }

    /// Two repositories in one box. In a shared mirror both wrote `main` and
    /// `origin/main`, and git refused every fetch of the second ("did not
    /// send all necessary objects").
    #[cfg(unix)]
    #[tokio::test]
    async fn every_checkout_of_a_box_refreshes_into_a_mirror_of_its_own() {
        let td = tempfile::tempdir().unwrap();
        let ssh = local_ssh(td.path());
        let (box_dir, root) = (td.path().join("box"), Path::new("/workspaces/agent"));
        let checkouts: Vec<_> = ["marketing", "platform"]
            .into_iter()
            .map(|name| {
                let (source, guest, tip) = provisioned(td.path(), name);
                let mirror = mirror_dir(&box_dir, root, &root.join(name));
                (source, guest, tip, mirror)
            })
            .collect();
        assert_ne!(checkouts[0].3, checkouts[1].3);

        for _ in 0..2 {
            for (source, guest, tip, mirror) in &checkouts {
                refresh(mirror, &ssh, &guest_url(guest), Some(source))
                    .await
                    .unwrap();
                assert_eq!(&git(mirror, &["rev-parse", "refs/fletch/head"]), tip);
                assert_eq!(&git(mirror, &["rev-parse", "refs/heads/main"]), tip);
            }
        }
        // Only the agent's own objects moved.
        for (source, _, tip, mirror) in &checkouts {
            let borrowed = git(source, &["rev-parse", "HEAD"]);
            assert_eq!(git(mirror, &["rev-parse", &format!("{tip}^")]), borrowed);
            let own = git(mirror, &["rev-list", "--all", "--not", "--alternate-refs"]);
            assert_eq!(&own, tip);
        }
    }

    /// A ref naming an object the mirror cannot reach makes git refuse every
    /// fetch.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_mirror_with_a_dangling_ref_is_rebuilt_from_the_guest() {
        let td = tempfile::tempdir().unwrap();
        let ssh = local_ssh(td.path());
        let (source, guest, tip) = provisioned(td.path(), "repo");
        let mirror = td.path().join("mirrors/repo.git");
        let url = guest_url(&guest);
        refresh(&mirror, &ssh, &url, Some(&source)).await.unwrap();
        let pull = "refs/pull/7/head";
        git(&guest, &["update-ref", pull, &tip]);

        let gone = "1234567890123456789012345678901234567890\n";
        std::fs::write(mirror.join("refs/heads/main"), gone).unwrap();
        std::fs::write(mirror.join("refs/fletch/head"), gone).unwrap();
        let moved = commit_file(&guest, "more.txt");

        refresh(&mirror, &ssh, &url, Some(&source)).await.unwrap();
        assert_eq!(git(&mirror, &["rev-parse", "refs/fletch/head"]), moved);
        assert_eq!(git(&mirror, &["rev-parse", "refs/heads/main"]), moved);
        // Or the next tracking sync would prune it from the guest.
        assert_eq!(git(&mirror, &["rev-parse", pull]), tip);
        git(&mirror, &["fsck", "--connectivity-only"]);
        assert!(!mirror.with_extension("rebuild").exists());
    }

    /// The user's repository prunes a commit the agent's work stands on. The
    /// fetch still succeeds (nothing new to bring), but a push from the
    /// mirror could no longer walk its history.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_mirror_whose_borrowed_history_was_pruned_is_rebuilt() {
        let td = tempfile::tempdir().unwrap();
        let ssh = local_ssh(td.path());
        let source = td.path().join("source");
        init_repo(&source);
        commit_file(&source, "base.txt");
        git(&source, &["checkout", "-q", "-b", "feat"]);
        let borrowed = commit_file(&source, "feat.txt");
        git(&source, &["checkout", "-q", "main"]);
        let guest = clone_elsewhere(td.path(), &source, "guest");
        git(&guest, &["checkout", "-q", "-b", "work", "origin/feat"]);
        git(&guest, &["update-ref", "-d", "refs/remotes/origin/feat"]);
        let tip = commit_file(&guest, "work.txt");
        let mirror = td.path().join("mirrors/repo.git");
        let url = guest_url(&guest);
        refresh(&mirror, &ssh, &url, Some(&source)).await.unwrap();

        git(&source, &["branch", "-q", "-D", "feat"]);
        git(&source, &["reflog", "expire", "--expire=now", "--all"]);
        git(&source, &["gc", "-q", "--prune=now"]);
        assert!(!connected(&mirror).await.unwrap());

        refresh(&mirror, &ssh, &url, Some(&source)).await.unwrap();
        assert_eq!(git(&mirror, &["rev-parse", "refs/heads/work"]), tip);
        assert_eq!(git(&mirror, &["rev-parse", &format!("{tip}^")]), borrowed);
        git(&mirror, &["fsck", "--connectivity-only"]);
    }

    /// A fetch that fails says nothing about the mirror: a sound one is left
    /// alone, and a broken one stays until a rebuild can fetch.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_guest_that_cannot_be_fetched_from_never_costs_the_mirror() {
        let td = tempfile::tempdir().unwrap();
        let ssh = local_ssh(td.path());
        let (source, guest, tip) = provisioned(td.path(), "repo");
        let mirror = td.path().join("mirrors/repo.git");
        refresh(&mirror, &ssh, &guest_url(&guest), Some(&source))
            .await
            .unwrap();
        // Not git's: it goes with the directory if the mirror is replaced.
        let kept = mirror.join("kept");
        std::fs::write(&kept, "").unwrap();
        let nowhere = guest_url(&td.path().join("no-such-checkout"));

        refresh(&mirror, &ssh, &nowhere, Some(&source))
            .await
            .unwrap_err();
        assert_eq!(git(&mirror, &["rev-parse", "refs/fletch/head"]), tip);

        let gone = "1234567890123456789012345678901234567890\n";
        std::fs::write(mirror.join("refs/heads/lost"), gone).unwrap();
        refresh(&mirror, &ssh, &nowhere, Some(&source))
            .await
            .unwrap_err();
        assert!(kept.exists());
        assert!(!mirror.with_extension("rebuild").exists());

        // A fetch that fails for the guest's own reasons (here an unborn
        // HEAD) into a sound mirror does not replace it either.
        std::fs::remove_file(mirror.join("refs/heads/lost")).unwrap();
        git(&guest, &["checkout", "-q", "--orphan", "empty"]);
        refresh(&mirror, &ssh, &guest_url(&guest), Some(&source))
            .await
            .unwrap_err();
        assert!(kept.exists());
    }

    /// A refresh that reaches the guest while another of the same mirror is
    /// still fetching waits for it: both write the same names there, and a
    /// turn's refresh runs behind its send, where the one a push opens with
    /// (or a stop's) can meet it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_refresh_waits_for_the_one_in_flight_on_its_mirror() {
        let td = tempfile::tempdir().unwrap();
        let guest = td.path().join("guest");
        init_repo(&guest);
        let tip = commit_file(&guest, "a");
        let mirror = td.path().join("mirror.git");
        let (reached, go) = (td.path().join("reached"), td.path().join("go"));

        // The channel's ssh, stood in for: it notes that a fetch reached the
        // guest, holds it until `go` exists, then serves the guest's
        // repository. Git first asks an ssh it does not know for `-G`.
        let ssh = td.path().join("ssh.sh");
        std::fs::write(
            &ssh,
            format!(
                "[ \"$1\" = -G ] && exit 1\n\
                 echo fetch >> '{reached}'\n\
                 while [ ! -e '{go}' ]; do sleep 0.05; done\n\
                 exec git upload-pack '{guest}'\n",
                reached = reached.display(),
                go = go.display(),
                guest = guest.display(),
            ),
        )
        .unwrap();
        let ssh = format!("sh '{}'", ssh.display());
        let fetches = || std::fs::read_to_string(&reached).map_or(0, |s| s.lines().count());
        let refreshing = || {
            let (mirror, ssh) = (mirror.clone(), ssh.clone());
            tokio::spawn(async move { refresh(&mirror, &ssh, "box:/guest/checkout", None).await })
        };

        let first = refreshing();
        while fetches() == 0 {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        let second = refreshing();
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(fetches(), 1, "two refreshes of one mirror fetched at once");

        std::fs::write(&go, "").unwrap();
        first.await.unwrap().unwrap();
        second.await.unwrap().unwrap();
        assert_eq!(fetches(), 2);
        assert_eq!(git(&mirror, &["rev-parse", "refs/fletch/head"]), tip);
    }

    /// The tracking sync leaves the guest's `origin/HEAD` symref, and the
    /// branch it names, standing — the mirror has no `origin/HEAD` of its own
    /// to send — while it still moves and prunes every branch. A prune of
    /// `origin/HEAD` deletes through the symref, and the base went with it.
    #[test]
    fn the_tracking_sync_keeps_origin_head_and_the_base_it_names() {
        let td = tempfile::tempdir().unwrap();
        let guest = td.path().join("guest");
        init_repo(&guest);
        let base = commit_file(&guest, "a");
        git(&guest, &["update-ref", "refs/remotes/origin/main", &base]);
        git(&guest, &["update-ref", "refs/remotes/origin/gone", &base]);
        git(
            &guest,
            &[
                "symbolic-ref",
                "refs/remotes/origin/HEAD",
                "refs/remotes/origin/main",
            ],
        );
        git(&guest, &["checkout", "-q", "-b", "work"]);
        let moved = commit_file(&guest, "b");

        // The mirror after a transport fetch: the remote's branches, `main`
        // moved on, `gone` deleted upstream, and no `origin/HEAD`.
        let mirror = bare(td.path(), "mirror.git");
        git(
            &mirror,
            &[
                "fetch",
                "-q",
                guest.to_str().unwrap(),
                "refs/heads/*:refs/heads/*",
            ],
        );
        git(&mirror, &["update-ref", "refs/remotes/origin/main", &moved]);
        git(
            &mirror,
            &["update-ref", "refs/remotes/origin/feat/x", &base],
        );

        let mut args = vec!["push", "-q", guest.to_str().unwrap()];
        args.extend(TRACKING_SYNC);
        git(&mirror, &args);

        let refs = git(
            &guest,
            &[
                "for-each-ref",
                "--format=%(refname) %(objectname) %(symref)",
                "refs/remotes/origin",
            ],
        );
        assert_eq!(
            refs.lines().map(str::trim_end).collect::<Vec<_>>(),
            vec![
                format!("refs/remotes/origin/HEAD {moved} refs/remotes/origin/main"),
                format!("refs/remotes/origin/feat/x {base}"),
                format!("refs/remotes/origin/main {moved}"),
            ],
        );
    }
}
