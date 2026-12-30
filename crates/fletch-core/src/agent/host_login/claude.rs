//! The host owns every claude login. A sandboxed claude can't refresh its own
//! OAuth token (the refresh needs lock files and a Keychain write the sandbox
//! denies, and a box has no Keychain at all), and it must never hold the
//! long-lived refresh token anyway. So the app reads each account's stored
//! login, refreshes it when it is about to lapse, writes the rotated pair back
//! where claude keeps it, and hands the agent only the short-lived access
//! token as `CLAUDE_CODE_OAUTH_TOKEN`.
//!
//! The flow (single-flight refresh, write-back, a rotated pair the store
//! refused kept in memory and retried, the refused-refresh mark) is the
//! engine's (`host_login`). What is claude's own: the store (the Keychain item
//! or `.credentials.json`), the placeholder rule, the 4 KB fit check, the
//! margin, and the sign-in server's request and answers.

use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde_json::Value;

use super::{Creds, Demand, HostLogin, LoginProvider, RefreshFailure};
use crate::agent::accounts;

pub const TOKEN_URL: &str = "https://platform.claude.com/v1/oauth/token";

/// Claude Code's public OAuth client — the one its own `/login` registers the
/// login under, so it is the only client its refresh tokens are valid for.
const CLIENT_ID: &str = "9d1c250a-e61b-44d9-88ed-5944d1962f5e";

const SCOPES: &str =
    "user:profile user:inference user:sessions:claude_code user:mcp_servers user:file_upload";

/// A refresh runs ahead of a launch, so a slow sign-in server must cost the
/// launch seconds, not its whole spawn budget.
const TIMEOUT: Duration = Duration::from_secs(5);

/// How much a refresh may grow the stored blob: new tokens of a different
/// length, a `refreshTokenExpiresAt` that wasn't there. The fit check before a
/// refresh adds it, since the exact answer is only known once the old refresh
/// token is already spent.
const GROWTH_SLACK: usize = 256;

/// How close to expiry a stored access token is refreshed before a launch, and
/// how close a live agent's token may get before its next turn relaunches it.
/// A launched claude can't swap its token, so this is the runway every turn
/// starts with: long enough that ordinary turns finish on it, short enough
/// that a ~8h token is refreshed about once a working day, keeping the
/// rotations (and the chance of racing the user's own terminal `claude` on
/// the default login) rare. A turn that outlives it hits a 401, which the
/// supervisor answers with one refresh-and-relaunch.
pub const REFRESH_MARGIN_MS: i64 = 30 * 60 * 1000;

/// A claude OAuth access token and when it lapses. `Debug` prints the expiry
/// only.
#[derive(Clone)]
pub struct AccessToken {
    secret: String,
    expires_at_ms: i64,
}

impl AccessToken {
    pub fn secret(&self) -> &str {
        &self.secret
    }

    pub fn expires_at_ms(&self) -> i64 {
        self.expires_at_ms
    }

    #[cfg(test)]
    pub(crate) fn for_test(secret: &str, expires_at_ms: i64) -> Self {
        Self {
            secret: secret.to_string(),
            expires_at_ms,
        }
    }
}

impl fmt::Debug for AccessToken {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AccessToken")
            .field("expires_at_ms", &self.expires_at_ms)
            .finish_non_exhaustive()
    }
}

/// Whether a token lapsing at `expires_at_ms` is inside [`REFRESH_MARGIN_MS`]
/// (or past it) at `now_ms`.
pub fn needs_refresh(expires_at_ms: i64, now_ms: i64) -> bool {
    expires_at_ms - now_ms <= REFRESH_MARGIN_MS
}

/// Why no token could be had. Every message is fixed text plus, for
/// `Unavailable`, a transport reason — never anything read from a credential.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LoginError {
    SignedOut,
    /// The refresh token was refused: the login was revoked, or its ~30-day
    /// lifetime ran out. Only a new sign-in helps.
    Revoked,
    /// The token is past its expiry and the refresh could not be completed
    /// (network, a server error, an unreadable store, a login too large to
    /// store back). The stored login is untouched, so a later attempt may
    /// still succeed.
    Unavailable(String),
}

impl fmt::Display for LoginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::SignedOut => f.write_str(
                "This Claude account isn't signed in. Sign it in under Settings → Providers.",
            ),
            Self::Revoked => f.write_str(
                "This Claude login has expired or was revoked. Sign in again under Settings → Providers.",
            ),
            Self::Unavailable(reason) => write!(f, "Couldn't use this Claude login: {reason}"),
        }
    }
}

impl From<super::LoginError> for LoginError {
    fn from(e: super::LoginError) -> Self {
        match e {
            super::LoginError::SignedOut => Self::SignedOut,
            super::LoginError::Revoked => Self::Revoked,
            super::LoginError::Unavailable(reason) => Self::Unavailable(reason),
        }
    }
}

impl From<LoginError> for crate::error::Error {
    fn from(e: LoginError) -> Self {
        launch_failure(&e, e.to_string())
    }
}

/// `error` as a launch's failure, in `words`: a login that is gone is a
/// sign-in owed, one that could not be read just now is not.
fn launch_failure(error: &LoginError, words: String) -> crate::error::Error {
    match error {
        LoginError::SignedOut | LoginError::Revoked => crate::error::Error::SignInOwed(words),
        LoginError::Unavailable(_) => crate::error::Error::Other(words),
    }
}

/// The token a launch of claude under the account in `account_dir` (`None` =
/// the default account) runs with, refreshed first when it is inside
/// [`REFRESH_MARGIN_MS`]. A refresh that can't be made or fails for a reason
/// other than a revoked login still yields the stored token while it is
/// unexpired.
pub async fn access_token_for_launch(
    account_dir: Option<&Path>,
) -> Result<AccessToken, LoginError> {
    credential(account_dir, Demand::Launch).await
}

/// A token to replace one the API rejected (a 401) although it was not yet
/// due: the store's newer token if someone already refreshed past
/// `rejected_expires_at_ms`, else a forced refresh.
pub async fn replace_rejected_token(
    account_dir: Option<&Path>,
    rejected_expires_at_ms: i64,
) -> Result<AccessToken, LoginError> {
    credential(
        account_dir,
        Demand::Replace {
            rejected_expires_at_ms,
        },
    )
    .await
}

/// The engine's flow for the account in `account_dir`, on a blocking task —
/// including naming the store, which can ask the Keychain.
async fn credential(account_dir: Option<&Path>, demand: Demand) -> Result<AccessToken, LoginError> {
    let account_dir = account_dir.map(Path::to_path_buf);
    tokio::task::spawn_blocking(move || {
        let login =
            ClaudeLogin::for_account(account_dir.as_deref()).ok_or(LoginError::SignedOut)?;
        HostLogin::new(login)
            .credential(demand)
            .map_err(LoginError::from)
    })
    .await
    .map_err(|e| LoginError::Unavailable(format!("credential store task failed: {e}")))?
}

/// The token a claude agent stamped with `account` launches with. A managed
/// account without a usable login fails the launch: running it under any
/// other credential would be running it as someone else. The default account
/// degrades to no token only when something else can sign the launch in, such
/// as an auth var in the user's shell. Otherwise it fails with the reason:
/// every sandbox closes the Keychain and the credential files to the
/// agent, so a claude launched with nothing would only end each turn on its
/// own "Not logged in · Please run /login", which the user can't act on from
/// a chat.
/// `rejected_expires_at_ms` is set when the agent's last token drew a 401.
pub async fn launch_token(
    account: Option<&str>,
    rejected_expires_at_ms: Option<i64>,
) -> crate::error::Result<Option<AccessToken>> {
    let dir = accounts::existing_account_dir("claude", account)?;
    let token = match rejected_expires_at_ms {
        Some(rejected) => replace_rejected_token(dir.as_deref(), rejected).await,
        None => access_token_for_launch(dir.as_deref()).await,
    };
    match (token, dir) {
        (Ok(token), _) => Ok(Some(token)),
        (Err(e), Some(_)) => Err(e.into()),
        (Err(e), None) => {
            // Both checks shell out (the login-shell env, `security`), so
            // they run off the runtime.
            let error = e.clone();
            let refusal = tokio::task::spawn_blocking(move || {
                default_launch_refusal(&error, fallback_login_present(), default_store_description)
            })
            .await
            .unwrap_or(None);
            match refusal {
                None => {
                    tracing::warn!(error = %e, "default claude login unusable; launching on the shell's own credential");
                    Ok(None)
                }
                Some(reason) => {
                    tracing::warn!(error = %e, "default claude login unusable and nothing else can sign the launch in");
                    Err(launch_failure(&e, reason))
                }
            }
        }
    }
}

/// Why a default-account launch without a host login is refused, or `None`
/// when `fallback` (a shell auth var, say) can sign it in instead. `store` names where the login was looked for, so a login kept
/// under another name is diagnosable from the message alone.
fn default_launch_refusal(
    error: &LoginError,
    fallback: bool,
    store: impl FnOnce() -> String,
) -> Option<String> {
    if fallback {
        return None;
    }
    const SIGN_IN: &str = "Sign in under Settings → Providers → Claude Code";
    Some(match error {
        LoginError::SignedOut => format!(
            "No Claude Code login for Fletch to launch with: nothing in {}, and no API key \
             or cloud-provider setup in your shell. Agents can't run /login themselves. \
             {SIGN_IN}.",
            store()
        ),
        LoginError::Revoked => {
            format!("Claude Code's login expired or was revoked. {SIGN_IN}.")
        }
        LoginError::Unavailable(reason) => format!(
            "Claude Code's login couldn't be used: {reason}. Agents can't reach the Keychain \
             themselves, so the launch needs the host to read it. {SIGN_IN} if this persists."
        ),
    })
}

/// Where the default account's login was looked for, for a refusal message:
/// the Keychain service (which carries no path) and the credentials file by
/// its generic name, never a path that names the user.
fn default_store_description() -> String {
    let service = default_keychain_service();
    let dir = match accounts::claude_config_override() {
        Some(_) => "the config dir your shell's CLAUDE_CONFIG_DIR names",
        None => "~/.claude",
    };
    format!("the Keychain item `{service}` or {dir}/.credentials.json")
}

/// macOS Keychain service Claude Code stores its login under; the password
/// payload is the same JSON as `~/.claude/.credentials.json`.
const KEYCHAIN_SERVICE: &str = "Claude Code-credentials";

/// Env vars that route claude to a cloud provider's own credentials (AWS,
/// GCP, Azure), which the agent reads from the shell and the home dir itself.
const CLOUD_PROVIDER_VARS: [&str; 3] = [
    "CLAUDE_CODE_USE_BEDROCK",
    "CLAUDE_CODE_USE_VERTEX",
    "CLAUDE_CODE_USE_FOUNDRY",
];

/// The config dir whose `.credentials.json` claude reads: the relocated
/// `CLAUDE_CONFIG_DIR` if set, else `~/.claude`.
fn credentials_config_dir(relocated: Option<PathBuf>, home: Option<&Path>) -> Option<PathBuf> {
    relocated.or_else(|| home.map(|h| h.join(".claude")))
}

/// The Keychain item the default account's login lives under: the one claude
/// names for the user's relocated config dir.
fn default_keychain_service() -> String {
    claude_keychain_service(accounts::claude_config_override().as_deref())
}

/// The Keychain service claude keeps a login under for `config_dir`: the plain
/// service for the default `~/.claude`, else the service plus the first eight
/// hex chars of the SHA-256 of the directory path, which is how claude keeps
/// one login per `CLAUDE_CONFIG_DIR`. The path is hashed exactly as the env var
/// carries it, so callers pass the same string they set.
pub(crate) fn claude_keychain_service(config_dir: Option<&Path>) -> String {
    use sha2::{Digest, Sha256};
    match config_dir {
        None => KEYCHAIN_SERVICE.to_string(),
        Some(dir) => {
            let digest = Sha256::digest(dir.as_os_str().as_encoded_bytes());
            let hex: String = digest.iter().take(4).map(|b| format!("{b:02x}")).collect();
            format!("{KEYCHAIN_SERVICE}-{hex}")
        }
    }
}

/// Whether `.credentials.json` holds a claude login; see
/// [`stored_access_token`] for the bar.
pub(crate) fn credentials_file_usable(contents: Option<&[u8]>) -> bool {
    contents.and_then(stored_access_token).is_some()
}

/// Whether the default account's credentials file holds a login.
fn default_credentials_file_usable() -> bool {
    credentials_config_dir(
        accounts::claude_config_override(),
        dirs::home_dir().as_deref(),
    )
    .is_some_and(|dir| {
        credentials_file_usable(std::fs::read(dir.join(".credentials.json")).ok().as_deref())
    })
}

/// Whether the user's shell carries an auth var that signs claude in.
fn shell_login_present() -> bool {
    accounts::ambient_credential_vars("claude")
        .iter()
        .any(|var| crate::agent::env_key_present(var))
}

/// Whether a claude `settings.json` names an `apiKeyHelper`: a script claude
/// runs for its key, so no stored login or env var is needed. The value is
/// tested for emptiness only.
fn settings_name_an_api_key_helper(contents: Option<&[u8]>) -> bool {
    serde_json::from_slice::<Value>(contents.unwrap_or_default())
        .ok()
        .and_then(|v| {
            v.get("apiKeyHelper")?
                .as_str()
                .map(|s| !s.trim().is_empty())
        })
        .unwrap_or(false)
}

/// Whether a default-account launch that got no host login can still sign in
/// some other way: an auth var in the user's shell, a cloud provider routing
/// var, or an `apiKeyHelper` in the user's claude settings. The Keychain and
/// credentials file are deliberately not counted: the host just failed to use
/// them, and every sandbox closes them to the agent.
fn fallback_login_present() -> bool {
    shell_login_present()
        || CLOUD_PROVIDER_VARS
            .iter()
            .any(|var| crate::agent::env_key_present(var))
        || settings_name_an_api_key_helper(
            credentials_config_dir(
                accounts::claude_config_override(),
                dirs::home_dir().as_deref(),
            )
            .and_then(|dir| std::fs::read(dir.join("settings.json")).ok())
            .as_deref(),
        )
}

/// Whether the host has a usable claude login, for Settings' sign-in status
/// (`agent::auth_probe`), which polls while the pane is open. The Keychain step
/// is presence-only: `security find-generic-password` without `-w`, so the
/// credential is never read and macOS never prompts.
pub fn host_login_present() -> bool {
    crate::keychain::item_present(&default_keychain_service(), None)
        || default_credentials_file_usable()
        || shell_login_present()
}

/// Whether a refresh of the account in `account_dir` was refused and nothing
/// has changed in its store since — Settings' "sign in again". Costs nothing
/// unless a refusal is on record: only then is the store's stamp (the
/// Keychain item's metadata, or the file's) read, and never the password.
pub fn is_revoked(account_dir: Option<&Path>) -> bool {
    ClaudeLogin::for_account(account_dir).is_some_and(|login| HostLogin::new(login).is_revoked())
}

/// The access token in a stored credential blob (`.credentials.json` or the
/// Keychain password, which share the shape), when it holds a login at all: a
/// non-empty token with `expiresAt > 0`. A macOS login leaves an `expiresAt: 0`
/// placeholder file on disk next to the real Keychain item; counting it would
/// launch an agent into a login prompt it can't answer. An expired token still
/// counts: the host refreshes it before any launch.
pub(crate) fn stored_access_token(contents: &[u8]) -> Option<String> {
    let json: Value = serde_json::from_slice(contents).ok()?;
    parse_pair(&json).map(|pair| pair.access)
}

struct Pair {
    access: String,
    refresh: Option<String>,
    expires_at_ms: i64,
}

fn parse_pair(json: &Value) -> Option<Pair> {
    let oauth = json.get("claudeAiOauth")?;
    let access = oauth
        .get("accessToken")?
        .as_str()
        .map(str::trim)
        .filter(|t| !t.is_empty())?
        .to_string();
    let expires_at_ms = oauth.get("expiresAt")?.as_i64().filter(|e| *e > 0)?;
    let refresh = oauth
        .get("refreshToken")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|t| !t.is_empty())
        .map(str::to_string);
    Some(Pair {
        access,
        refresh,
        expires_at_ms,
    })
}

/// Fold a refresh answer into the stored blob. Only the fields the refresh
/// owns change; everything else — scopes, plan, MCP logins, fields a newer
/// claude added — is written back exactly as read.
fn apply_grant(json: &mut Value, grant: &TokenGrant, now_ms: i64) -> Option<i64> {
    let oauth = json.get_mut("claudeAiOauth")?.as_object_mut()?;
    let expires_at_ms = now_ms + grant.expires_in_s * 1000;
    oauth.insert("accessToken".into(), grant.access_token.clone().into());
    oauth.insert("expiresAt".into(), expires_at_ms.into());
    if let Some(refresh) = &grant.refresh_token {
        oauth.insert("refreshToken".into(), refresh.clone().into());
    }
    if let Some(lifetime) = grant.refresh_token_expires_in_s {
        oauth.insert(
            "refreshTokenExpiresAt".into(),
            (now_ms + lifetime * 1000).into(),
        );
    }
    Some(expires_at_ms)
}

/// Where a login was read from, and so where it is written back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// The Keychain item, owned by `account`.
    Keychain {
        account: String,
    },
    File,
}

pub(crate) struct TokenGrant {
    access_token: String,
    refresh_token: Option<String>,
    expires_in_s: i64,
    refresh_token_expires_in_s: Option<i64>,
    /// Whether the request that earned it carried the `scope` field; false
    /// once the server refused the field and the refresh went without it.
    scoped: bool,
}

impl fmt::Debug for TokenGrant {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("TokenGrant")
            .field("expires_in_s", &self.expires_in_s)
            .field("rotated", &self.refresh_token.is_some())
            .field("scoped", &self.scoped)
            .finish_non_exhaustive()
    }
}

fn parse_grant(body: &Value) -> Option<TokenGrant> {
    Some(TokenGrant {
        access_token: body
            .get("access_token")?
            .as_str()
            .filter(|t| !t.is_empty())?
            .to_string(),
        refresh_token: body
            .get("refresh_token")
            .and_then(Value::as_str)
            .filter(|t| !t.is_empty())
            .map(str::to_string),
        expires_in_s: body.get("expires_in")?.as_i64().filter(|s| *s > 0)?,
        refresh_token_expires_in_s: body
            .get("refresh_token_expires_in")
            .and_then(Value::as_i64)
            .filter(|s| *s > 0),
        scoped: true,
    })
}

/// One account's claude login on the engine: its store and its sign-in
/// server.
struct ClaudeLogin {
    store: HostStore,
    token_url: String,
}

impl ClaudeLogin {
    fn for_account(account_dir: Option<&Path>) -> Option<Self> {
        Some(Self {
            store: HostStore::for_account(account_dir)?,
            token_url: TOKEN_URL.to_string(),
        })
    }
}

impl LoginProvider for ClaudeLogin {
    type Place = Place;
    type Grant = TokenGrant;
    type Launch = AccessToken;
    const PROVIDER: &'static str = "claude";

    fn key(&self) -> String {
        self.store.service.clone()
    }

    fn stamp(&self) -> Option<String> {
        self.store.stamp()
    }

    fn load(&self) -> Result<Option<(String, Place)>, String> {
        self.store.load()
    }

    fn parse(&self, json: &Value) -> Option<Creds> {
        let pair = parse_pair(json)?;
        Some(Creds {
            refresh: pair.refresh,
            expires_at_ms: Some(pair.expires_at_ms),
        })
    }

    fn due(&self, creds: &Creds, _json: &Value, now_ms: i64) -> bool {
        creds
            .expires_at_ms
            .map_or(true, |expires| needs_refresh(expires, now_ms))
    }

    /// `security -i` takes one line of about 4 KB, and a refresh may grow
    /// the login by up to [`GROWTH_SLACK`].
    fn fits(&self, place: &Place, len: usize) -> bool {
        self.store.fits(place, len + GROWTH_SLACK)
    }

    fn refresh(&self, refresh_token: &str) -> Result<TokenGrant, RefreshFailure> {
        let grant = request_refresh(&self.token_url, refresh_token);
        if let Ok(grant) = &grant {
            tracing::info!(
                rotated = grant.refresh_token.is_some(),
                scoped = grant.scoped,
                "claude login refreshed"
            );
        }
        grant
    }

    fn apply(&self, json: &mut Value, grant: &TokenGrant, now_ms: i64) -> bool {
        apply_grant(json, grant, now_ms).is_some()
    }

    fn save(&self, place: &Place, json: &Value) -> Result<(), String> {
        self.store.save(place, &json.to_string())
    }

    fn launch(&self, json: &Value, creds: &Creds) -> AccessToken {
        AccessToken {
            secret: parse_pair(json).map(|pair| pair.access).unwrap_or_default(),
            expires_at_ms: creds.expires_at_ms.unwrap_or_default(),
        }
    }

    fn mark_of(&self, stamp: Option<&str>, _json: &Value) -> Option<String> {
        stamp.map(str::to_string)
    }

    fn current_mark(&self) -> Option<String> {
        self.store.stamp()
    }

    /// Recorded so Settings still reads "sign in again" after a restart:
    /// the store's stamp only, never anything secret.
    fn mark_path(&self) -> Option<PathBuf> {
        super::mark_file("claude-revoked", &self.store.service)
    }
}

/// Where claude keeps a config dir's login: the Keychain item named for the
/// dir, else `<dir>/.credentials.json` (claude's fallback when it can't write
/// the Keychain, and the only store off macOS). Blocking.
struct HostStore {
    service: String,
    file: PathBuf,
}

impl HostStore {
    fn for_account(account_dir: Option<&Path>) -> Option<Self> {
        // The default account is wherever the user's own `CLAUDE_CONFIG_DIR`
        // relocates it, and claude names that dir's Keychain item for it.
        let relocated = match account_dir {
            Some(dir) => Some(dir.to_path_buf()),
            None => accounts::claude_config_override(),
        };
        let dir = match &relocated {
            Some(dir) => dir.clone(),
            None => dirs::home_dir()?.join(".claude"),
        };
        // The default account's item is the one Settings' presence probe
        // names, so the two can't disagree on where the login is.
        let service = match account_dir {
            Some(dir) => claude_keychain_service(Some(dir)),
            None => default_keychain_service(),
        };
        Some(Self {
            service,
            file: dir.join(".credentials.json"),
        })
    }

    fn file_stamp(&self) -> Option<String> {
        let meta = std::fs::metadata(&self.file).ok()?;
        let modified = meta
            .modified()
            .ok()?
            .duration_since(std::time::UNIX_EPOCH)
            .ok()?;
        Some(format!("file:{}:{}", modified.as_nanos(), meta.len()))
    }

    fn file_login(&self) -> Option<String> {
        let text = std::fs::read_to_string(&self.file).ok()?;
        stored_access_token(text.as_bytes()).map(|_| text)
    }

    /// A value that changes whenever the stored login does, without reading
    /// the secret. `None` = nothing stored.
    fn stamp(&self) -> Option<String> {
        match crate::keychain::item_stamp(&self.service) {
            Some(item) => Some(format!("keychain:{}", item.modified)),
            None => self.file_login().and_then(|_| self.file_stamp()),
        }
    }

    fn load(&self) -> Result<Option<(String, Place)>, String> {
        if let Some(item) = crate::keychain::item_stamp(&self.service) {
            // The item the stamp named, so a refused read can't fall through
            // to another item of the service and launch (or write back) a
            // login that isn't this one's.
            match crate::keychain::read_password(&self.service, item.account.as_deref()) {
                Some(json) if stored_access_token(json.as_bytes()).is_some() => {
                    let account = item
                        .account
                        .or_else(|| std::env::var("USER").ok())
                        .ok_or_else(|| "no Keychain account name for the login".to_string())?;
                    return Ok(Some((json, Place::Keychain { account })));
                }
                // An item without a claude login (MCP logins only) defers to
                // the file, as claude itself does.
                Some(_) => {}
                None => {
                    return Err(
                        "the Keychain item couldn't be read (locked, or access was denied)".into(),
                    )
                }
            }
        }
        Ok(self.file_login().map(|json| (json, Place::File)))
    }

    /// Whether a blob of `len` bytes can be written back to `place` whole.
    fn fits(&self, place: &Place, len: usize) -> bool {
        match place {
            Place::Keychain { account } => {
                crate::keychain::password_fits(&self.service, account, len)
            }
            Place::File => true,
        }
    }

    fn save(&self, place: &Place, json: &str) -> Result<(), String> {
        match place {
            Place::Keychain { account } => {
                crate::keychain::write_password(&self.service, account, json)
            }
            Place::File => {
                crate::agent::credential_file::write_private_file(&self.file, json.as_bytes())
                    .map_err(|e| e.to_string())
            }
        }
    }
}

/// One refresh at `url`, run to completion from the engine's blocking thread
/// (`super::run_request`). A server that refuses the `scope` field gets the
/// request again without it.
fn request_refresh(url: &str, refresh_token: &str) -> Result<TokenGrant, RefreshFailure> {
    let url = url.to_string();
    let refresh_token = refresh_token.to_string();
    super::run_request(async move {
        let client = reqwest::Client::builder()
            .user_agent("Fletch")
            .timeout(TIMEOUT)
            .build()
            .map_err(|e| RefreshFailure::Failed(format!("http client: {e}")))?;
        let mut answer = post(&client, &url, &refresh_token, true).await?;
        let mut scoped = true;
        if answer.0 == 400 && oauth_error(answer.1.as_ref()) == Some("invalid_scope") {
            scoped = false;
            answer = post(&client, &url, &refresh_token, false).await?;
        }
        let mut grant = interpret_refresh(answer.0, answer.1.as_ref())?;
        grant.scoped = scoped;
        Ok(grant)
    })
}

async fn post(
    client: &reqwest::Client,
    url: &str,
    refresh_token: &str,
    with_scope: bool,
) -> Result<(u16, Option<Value>), RefreshFailure> {
    let mut body = serde_json::json!({
        "grant_type": "refresh_token",
        "refresh_token": refresh_token,
        "client_id": CLIENT_ID,
    });
    if with_scope {
        body["scope"] = SCOPES.into();
    }
    let response =
        client.post(url).json(&body).send().await.map_err(|e| {
            RefreshFailure::Failed(format!("the sign-in server is unreachable ({e})"))
        })?;
    let status = response.status().as_u16();
    Ok((status, response.json::<Value>().await.ok()))
}

fn oauth_error(body: Option<&Value>) -> Option<&str> {
    body?.get("error")?.as_str()
}

/// A 401, or a 400 naming `invalid_grant` (revoked, expired, or already spent
/// by a rotation, per RFC 6749 §5.2), refuses the refresh token itself; any
/// other 400 is a malformed or unsupported request that a new sign-in would
/// not fix, so it, like anything else, leaves the stored pair valid for a
/// later try. The message names the status, and for a 400 only one of the
/// standard OAuth error codes; nothing else from the body, which may echo
/// credentials.
fn interpret_refresh(status: u16, body: Option<&Value>) -> Result<TokenGrant, RefreshFailure> {
    match status {
        200..=299 => body.and_then(parse_grant).ok_or_else(|| {
            RefreshFailure::Failed("the sign-in server answered without a token".into())
        }),
        401 => Err(RefreshFailure::Rejected),
        400 if oauth_error(body) == Some("invalid_grant") => Err(RefreshFailure::Rejected),
        400 => Err(RefreshFailure::Failed(match oauth_error(body) {
            Some(
                code @ ("invalid_request"
                | "unsupported_grant_type"
                | "invalid_client"
                | "invalid_scope"),
            ) => format!("the sign-in server answered 400 ({code})"),
            _ => "the sign-in server answered an unexpected 400".into(),
        })),
        other => Err(RefreshFailure::Failed(format!(
            "the sign-in server answered {other}"
        ))),
    }
}

#[cfg(test)]
mod tests;
