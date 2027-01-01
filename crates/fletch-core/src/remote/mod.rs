//! Paired-device remote access: a phone acts as a control panel for the agents
//! running on this Mac.
//!
//! The wire contract is `docs/remote-protocol.md` — every op mirrors an existing
//! Tauri command by name, argument keys and result DTO, so the dispatcher calls
//! the same supervisor/service functions the commands call and the phone can
//! reuse the desktop's TypeScript DTOs unchanged.
//!
//! Layout: `secure` re-exports the Noise channel and the host identity from
//! `fletch-proto` (shared with the mobile app), `auth` the
//! pairing codes and the device registry, `server` the WebSocket listener,
//! `relay` the outbound host link that carries off-LAN devices, `session` the
//! live-connection registry, `dispatch` the op allowlist, `events` the taps on
//! the engine's event stream, `push` the two alert triggers those taps raise,
//! `discovery` the LAN announcement (and the desktop's browse for other
//! hosts), `confirm` the Mac's side of a confirmed
//! pairing. This module owns the state those share
//! and the lifecycle of the listener, its announcement and the relay link.

mod auth;
pub mod confirm;
mod discovery;
mod dispatch;
mod events;
pub mod push;
mod relay;
#[cfg(test)]
mod relay_tests;
mod secure;
mod server;
mod session;
#[cfg(test)]
mod tests;

pub use auth::{DeviceStore, PairingTokens};
pub use discovery::{browse_nearby, NearbyHost};
pub use dispatch::{
    preset_scopes, Dispatch, DispatchFuture, DispatchResult, Scope, SupervisorDispatch,
    DICTATION_UNAVAILABLE, FORBIDDEN, UNKNOWN_OP,
};
pub use events::install_taps;
pub use relay::RelayStatus;
pub use secure::HostKey;

use std::net::Ipv4Addr;
use std::sync::Arc;

use parking_lot::Mutex;
use serde::Serialize;
use serde_json::Value;
use tokio::sync::broadcast;

use self::auth::DeviceRecord;
use self::relay::{RelayLink, RelayTiming};
use self::session::{Sessions, CLOSE_REPAIRED, CLOSE_RESTARTING, CLOSE_REVOKED};
use crate::error::{Error, Result};
// How deep the per-connection fan-out buffers, shared with the engine channel
// that feeds it: one number for the whole path (see `host::sink`).
use crate::host::sink::EVENT_BUFFER;

/// `settings` key mirroring whether the listener should run. Read once at
/// launch and rewritten by `remote_set_enabled`.
pub const ENABLED_SETTING: &str = "remote.enabled";
/// `settings` key holding a TCP port override.
pub const PORT_SETTING: &str = "remote.port";
/// `settings` key holding the relay base URL. Absent or empty means no relay.
/// The headless host reads it as stored (its `--relay`/`--no-relay` override
/// it); the desktop fills in [`DEFAULT_RELAY_URL`] whenever remote access is
/// on, see [`ensure_relay_setting`].
pub const RELAY_URL_SETTING: &str = "remote.relay_url";
/// Fletch's relay: what the desktop stores in [`RELAY_URL_SETTING`] when remote
/// access is on and nothing is stored there. Anyone can run their own; a URL
/// already in the setting is kept.
pub const DEFAULT_RELAY_URL: &str = "wss://relay.fletch.sh";

/// The relay URL the desktop runs with while remote access is on. The relay
/// is not a choice there — it is how a phone reaches this Mac off its network
/// — so with nothing in [`RELAY_URL_SETTING`] (absent, or blank from a relay
/// switched off back when Settings had a switch for it), [`DEFAULT_RELAY_URL`]
/// is written there and returned. A URL that is stored, someone's own relay,
/// is returned as it is.
///
/// Called at launch and when remote access is turned on. The headless host
/// never calls it, so `--relay`/`--no-relay` keep deciding there. A failed
/// write is logged and the default used anyway: the setting being stale must
/// not leave a phone unable to reach this Mac.
pub fn ensure_relay_setting(conn: &rusqlite::Connection) -> String {
    if let Some(url) =
        crate::database::get_setting(conn, RELAY_URL_SETTING).filter(|u| !u.trim().is_empty())
    {
        return url;
    }
    if let Err(e) = crate::database::set_setting(conn, RELAY_URL_SETTING, DEFAULT_RELAY_URL) {
        tracing::warn!(error = %e, "remote: default relay url not stored");
    }
    DEFAULT_RELAY_URL.to_string()
}
/// The pairing presets `begin_pairing` accepts, in the order a chooser should
/// offer them. Each one names a scope set in [`dispatch::preset_scopes`].
pub const PAIRING_PRESETS: [&str; 2] = ["full", "control"];
/// What a pairing grants when nobody says: today's undivided surface, so a
/// caller that predates presets keeps pairing exactly as it did.
pub const DEFAULT_PAIRING_PRESET: &str = "full";
/// Default listen port (protocol doc).
pub const DEFAULT_PORT: u16 = 47285;
/// The only path the listener serves.
pub const WS_PATH: &str = "/ws";

/// The pairing preset `preset` names ([`DEFAULT_PAIRING_PRESET`] for `None`)
/// and the scopes it grants (`dispatch::preset_scopes`). An unknown name is
/// refused rather than narrowed or widened: guessing would hand out access
/// nobody asked for.
fn pairing_preset(preset: Option<&str>) -> Result<(&str, Vec<Scope>)> {
    let preset = preset.unwrap_or(DEFAULT_PAIRING_PRESET);
    let scopes = dispatch::preset_scopes(preset).ok_or_else(|| {
        Error::Other(format!(
            "unknown pairing preset {preset:?}: expected one of {}",
            PAIRING_PRESETS.join(", ")
        ))
    })?;
    Ok((preset, scopes))
}

/// Same shape as the other `settings`-mirrored booleans in the crate
/// (`rpc::approval`, `codegraph`): anything but the literal `"true"` is off.
pub fn parse_enabled(raw: Option<&str>) -> bool {
    raw == Some("true")
}

/// A blank, absent or unparseable port setting falls back to the default rather
/// than refusing to listen.
pub fn parse_port(raw: Option<&str>) -> u16 {
    raw.and_then(|s| s.trim().parse::<u16>().ok())
        .filter(|p| *p != 0)
        .unwrap_or(DEFAULT_PORT)
}

/// Who the phone is talking to, sent in the `pair` and `hello` results.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostInfo {
    pub name: String,
    pub app_version: String,
    pub os: String,
}

/// The version the `fletch-remote-v2` prologue names. Changes are additive
/// within a version: a client gates on the lists below, never on this number or
/// on `HostInfo::app_version`.
pub const PROTOCOL_VERSION: u32 = 2;

/// What the host can do, sent in the `pair` and `hello` results so a client can
/// hide what this host lacks instead of guessing from its version. A result
/// without it is a host from before the field, which means exactly the v2
/// default set (`docs/remote-protocol.md`, "Compatibility").
#[derive(Debug, Clone, Serialize)]
pub struct Protocol {
    pub version: u32,
    /// Every op name a device may send: the dispatcher's allowlist plus the ones
    /// the session layer answers itself.
    pub ops: Vec<&'static str>,
    /// The forwarded-event whitelist.
    pub events: Vec<&'static str>,
    /// Named behaviours that are neither an op nor an event ([`FEATURES`]).
    pub features: Vec<&'static str>,
}

/// A paired device as Settings renders it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteDevice {
    pub device_id: String,
    pub name: String,
    pub platform: String,
    pub created_at: String,
    pub last_seen_at: Option<String>,
    pub connected: bool,
    /// Whether this device has an APNs token registered, i.e. whether push
    /// alerts reach it. The token itself never leaves the host — Settings only
    /// needs to know that it is there.
    pub push_enabled: bool,
    /// What this device may do (`dispatch::Scope`), fixed when it paired. A
    /// device paired before scopes existed reads as every scope. Changing it is
    /// a revoke and a re-pair.
    pub scopes: Vec<String>,
}

/// `remote_status`' reply.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteStatus {
    pub enabled: bool,
    pub listening: bool,
    pub port: u16,
    /// What a device sees this host called: the Sharing pane's Computer Name on
    /// macOS, else the hostname, or a `--name` override on a headless host.
    /// The same string [`host_info`] puts in `pair`/`hello` and the pairing
    /// URL, reported here because it is the only way the frontend can learn
    /// this machine's own name — `machine_name` is private to Rust.
    pub name: String,
    /// This host's public key, base64url without padding — the identity the
    /// pairing link carries and the phone pins. Empty only when the key could
    /// not be created, which `error` explains.
    pub host_id: String,
    /// Every address a phone could reach this host on, best candidate first.
    pub addresses: Vec<String>,
    pub devices: Vec<RemoteDevice>,
    /// The outbound relay link: the configured URL and how the link to it is
    /// doing. `off` when no URL is set or remote access is disabled.
    pub relay: RelayStatus,
    /// A standing problem with the remote surface itself, for the pane to show
    /// inline. Currently only one: `devices.json` is not writable, so pairing
    /// is refused because the credential would not survive a restart.
    pub error: Option<String>,
    /// A device waiting for this Mac to accept it, if one is. The same prompt
    /// `confirm::PAIR_REQUEST_EVENT` raised, for a window that missed it.
    pub pair_request: Option<confirm::PairPrompt>,
}

/// `remote_begin_pairing`' reply: the code to read out and the deep link to
/// encode as a QR.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairingInvite {
    pub token: String,
    pub url: String,
    pub expires_at: String,
    /// The preset this code grants when it is redeemed (`full` or `control`),
    /// so the pane can say what it is handing out.
    pub preset: String,
    /// That preset spelled out, for a client that would rather read the scopes
    /// than know the preset names.
    pub scopes: Vec<String>,
}

struct Inner {
    /// The user's intent, independent of whether a bind currently succeeds.
    enabled: bool,
    /// The configured port; `listening` reports the bound one.
    port: u16,
    server: Option<ServerHandle>,
    /// The configured relay base URL, normalized. `None` is "no relay", and is
    /// also what the status reports whether or not the link is running.
    relay_url: Option<String>,
    /// The live host link. `Some` only while remote access is on *and* a URL is
    /// set; dropping it asks the link to wind down.
    relay: Option<RelayLink>,
    /// Injectable so the relay tests do not sleep.
    relay_timing: RelayTiming,
    /// The LAN announcement, `Some` exactly while the listener runs (and the
    /// daemon could start). Replaced when the port moves.
    advertiser: Option<discovery::Advertiser>,
    /// Whether to announce at all. Off under test: the socket tests boot a
    /// host per test, and none of them should appear on the real network.
    discovery: bool,
    /// Run once by `stop`, where it has let go of this lock: how a test puts a
    /// `start` exactly where an overlapping one would land.
    #[cfg(test)]
    after_stop_unlock: Option<Box<dyn FnOnce() + Send>>,
}

struct ServerHandle {
    port: u16,
    /// Fires once to stop the accept loop. Live connections are closed through
    /// the session registry, which can also address one device at a time.
    shutdown: broadcast::Sender<()>,
}

/// Everything the remote surface shares: credentials, the event fan-out, the
/// live sessions and the listener handle. Held in Tauri managed state.
pub struct RemoteState {
    dispatch: Arc<dyn Dispatch>,
    devices: Arc<DeviceStore>,
    /// This host's static Noise identity, loaded (or created) once. `None` only
    /// when the remote dir is unusable — the same condition the device store
    /// reports — in which case `host_error` explains it and no connection can
    /// be served, because there is no identity to handshake with.
    host: Option<HostKey>,
    host_error: Option<String>,
    pairing: PairingTokens,
    prompts: confirm::PairPrompts,
    events: broadcast::Sender<Arc<str>>,
    /// Every live connection, so `RemoteDevice::connected` is a fact about
    /// sockets and a revoke can reach the socket it just de-authorized.
    sessions: Arc<Sessions>,
    inner: Mutex<Inner>,
}

impl RemoteState {
    /// Build the state, loading `devices.json` and `host_key` from `<dir>`
    /// (which is `<app_data_dir>/remote`), creating the host key on first use.
    /// Does not start the listener.
    ///
    /// Infallible on purpose: this is Tauri managed state, and a state that is
    /// not managed turns `remote_status` — which Settings calls on open — into
    /// a panic. An unusable remote dir instead reports itself through
    /// `RemoteStatus::error` and refuses to pair; a host key that cannot be
    /// written gets the same treatment, since it is the same failure.
    pub fn new(dir: &std::path::Path, dispatch: Arc<dyn Dispatch>) -> Arc<Self> {
        let (events, _) = broadcast::channel(EVENT_BUFFER);
        let (host, host_error) = match HostKey::load_or_create(dir, secure::HOST_KEY_FILE) {
            Ok(host) => (Some(host), None),
            Err(e) => {
                tracing::error!(error = %e, "remote: host key unavailable");
                (None, Some(e.to_string()))
            }
        };
        Arc::new(Self {
            dispatch,
            devices: Arc::new(DeviceStore::load(dir)),
            host,
            host_error,
            pairing: PairingTokens::new(),
            prompts: confirm::PairPrompts::default(),
            events,
            sessions: Arc::new(Sessions::new()),
            inner: Mutex::new(Inner {
                enabled: false,
                port: DEFAULT_PORT,
                server: None,
                relay_url: None,
                relay: None,
                relay_timing: RelayTiming::default(),
                advertiser: None,
                discovery: !cfg!(test),
                #[cfg(test)]
                after_stop_unlock: None,
            }),
        })
    }

    /// Shorten every relay wait, so the reconnect and wind-down paths can be
    /// tested without sleeping. Must be called before the link starts.
    #[cfg(test)]
    pub(in crate::remote) fn set_relay_timing(&self, timing: RelayTiming) {
        self.inner.lock().relay_timing = timing;
    }

    /// See `Inner::after_stop_unlock`.
    #[cfg(test)]
    pub(in crate::remote) fn after_stop_unlock(&self, run: impl FnOnce() + Send + 'static) {
        self.inner.lock().after_stop_unlock = Some(Box::new(run));
    }

    pub fn devices(&self) -> &Arc<DeviceStore> {
        &self.devices
    }

    /// The host ID: this host's public key, base64url without padding. Empty
    /// when the key could not be created, which `status().error` explains.
    pub fn host_id(&self) -> String {
        self.host
            .as_ref()
            .map(HostKey::public_base64)
            .unwrap_or_default()
    }

    /// The identity `server` handshakes with. `None` closes the connection.
    fn host_key(&self) -> Option<&HostKey> {
        self.host.as_ref()
    }

    pub fn pairing(&self) -> &PairingTokens {
        &self.pairing
    }

    /// The confirmed-pairing prompts. Their `set_confirmer` is how a host with
    /// a screen opts in; `answer` is the person's click.
    pub fn prompts(&self) -> &confirm::PairPrompts {
        &self.prompts
    }

    /// The configured relay base URL, as `set_relay` normalized it. The URL is
    /// the setting, not the link: it is answered whether or not the link is up.
    pub fn relay_url(&self) -> Option<String> {
        self.inner.lock().relay_url.clone()
    }

    /// Start listening on `port` (0 binds an ephemeral one, which the socket
    /// tests use), and bring the relay link up if a URL is configured. Returns
    /// the bound port. Idempotent: an already-running listener is left alone.
    ///
    /// Must be called from inside the async runtime — the bind itself is
    /// synchronous so that "port already in use" reaches the settings UI as an
    /// error rather than a log line.
    pub fn start(self: &Arc<Self>, port: u16) -> Result<u16> {
        let mut inner = self.inner.lock();
        if let Some(port) = inner.server.as_ref().map(|h| h.port) {
            inner.enabled = true;
            self.spawn_relay(&mut inner);
            crate::power::ActivityMonitor::global().set_remote_enabled(true);
            return Ok(port);
        }

        // Bind before recording the intent, so a port that cannot be opened
        // leaves the toggle off and the error on screen rather than a switch
        // that claims to be on.
        let std_listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .map_err(|e| Error::Other(format!("remote: cannot listen on port {port}: {e}")))?;
        std_listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(std_listener)?;
        let bound = listener.local_addr()?.port();

        let (shutdown, stop) = broadcast::channel(1);
        // Before anything can register: `stop` left the registry closing
        // every session that does.
        self.sessions.resume();
        tokio::spawn(server::accept_loop(self.clone(), listener, stop));
        inner.enabled = true;
        inner.port = port;
        inner.server = Some(ServerHandle {
            port: bound,
            shutdown,
        });
        self.advertise(&mut inner, bound);
        self.spawn_relay(&mut inner);
        tracing::info!(port = bound, "remote: listening");
        crate::power::ActivityMonitor::global().set_remote_enabled(true);
        Ok(bound)
    }

    /// Move the listener to `port`. Persisting the choice is the caller's job;
    /// this is the live half, and it never goes through `stop`: that closes
    /// devices with `4004`, which a phone reads as "remote access is off" and
    /// stops retrying.
    ///
    /// Off, only the recorded port changes, so `status().port` reports what
    /// the next `start` will bind. On, the new port is bound *first* — a clash
    /// leaves the old listener up and comes back as the error — then the old
    /// accept loop stops, its connections close with `1012` (which the phone
    /// retries), and the relay link is left alone: it routes on the host key,
    /// not the port, so relayed devices reconnect without noticing.
    ///
    /// Same runtime requirement as `start`.
    pub fn set_port(self: &Arc<Self>, port: u16) -> Result<u16> {
        let mut inner = self.inner.lock();
        let Some(current) = inner.server.as_ref().map(|h| h.port) else {
            inner.port = port;
            return Ok(port);
        };
        if current == port {
            return Ok(port);
        }
        let std_listener = std::net::TcpListener::bind((Ipv4Addr::UNSPECIFIED, port))
            .map_err(|e| Error::Other(format!("remote: cannot listen on port {port}: {e}")))?;
        std_listener.set_nonblocking(true)?;
        let listener = tokio::net::TcpListener::from_std(std_listener)?;
        let bound = listener.local_addr()?.port();

        let (shutdown, stop) = broadcast::channel(1);
        tokio::spawn(server::accept_loop(self.clone(), listener, stop));
        let old = inner.server.replace(ServerHandle {
            port: bound,
            shutdown,
        });
        inner.port = port;
        self.advertise(&mut inner, bound);
        if let Some(old) = old {
            let _ = old.shutdown.send(());
            tracing::info!(from = old.port, to = bound, "remote: listener moved");
        }
        // Under the lifecycle lock, like every sweep of the registry: see
        // `stop`.
        self.sessions.close_all(CLOSE_RESTARTING);
        drop(inner);
        Ok(bound)
    }

    /// Stop listening, close every live connection with 4004 (and any that
    /// registers until the next `start`), drop the relay link, and forget the
    /// outstanding pairing codes.
    ///
    /// Order matters. `Sessions::stop` only *queues* a close on each session,
    /// and a relayed session's close frame travels out over the link — so the
    /// sessions are asked to close while the link is still up, and the link
    /// handle is dropped after, which asks the link task to flush what those
    /// sessions queued (bounded by `RelayTiming::shutdown_grace`) before it
    /// hangs up. The doc's ordering: the host's own 4004 goes out first over
    /// the virtual connections, and the relay's own 4404 follows from the link
    /// dropping.
    ///
    /// The whole transition happens under the lifecycle lock, as `start`'s
    /// does, so the two never interleave: a `start` that got in between the
    /// listener going and the registry being stopped would be left listening
    /// and reported on, with the registry then closing every connection it
    /// accepted and its new pairing codes cleared. Only the two handles are
    /// let go after the lock, in the order above.
    pub fn stop(&self) {
        let mut inner = self.inner.lock();
        inner.enabled = false;
        if let Some(handle) = inner.server.take() {
            let _ = handle.shutdown.send(());
            tracing::info!(port = handle.port, "remote: stopped");
        }
        let link = inner.relay.take();
        // Withdrawn with the listener: a phone must not list a Mac that will
        // refuse it.
        let advertiser = inner.advertiser.take();
        self.sessions.stop();
        self.pairing.clear();
        crate::power::ActivityMonitor::global().set_remote_enabled(false);
        #[cfg(test)]
        let unlocked = inner.after_stop_unlock.take();
        drop(inner);
        #[cfg(test)]
        if let Some(run) = unlocked {
            run();
        }
        // Outside the lock, since the goodbye is waited for.
        drop(advertiser);
        drop(link);
    }

    /// Withdraw the LAN announcement and nothing else: the process is going
    /// away, and a phone should drop this host from its nearby list now rather
    /// than when the record's TTL lapses. Both hosts' exit paths call it — the
    /// desktop's `ExitRequested`, and the termination-signal listener `boot`
    /// installs. Idempotent.
    pub fn withdraw_announcement(&self) {
        let advertiser = self.inner.lock().advertiser.take();
        drop(advertiser);
    }

    /// Set (or clear) the relay base URL and bring the link in line with it.
    ///
    /// Normalizes as the doc does: trimmed, empty means no relay, and only
    /// `ws://`/`wss://` are accepted — a typo is worth an error in Settings
    /// rather than a link that can never connect.
    pub fn set_relay(self: &Arc<Self>, url: Option<String>) -> Result<()> {
        let url = match url.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
            None => None,
            Some(url) if url.starts_with("ws://") || url.starts_with("wss://") => {
                Some(url.trim_end_matches('/').to_string())
            }
            Some(url) => {
                return Err(Error::Other(format!(
                    "A relay URL has to start with ws:// or wss://, and {url} does not."
                )))
            }
        };
        let mut inner = self.inner.lock();
        inner.relay_url = url;
        // The old link goes first: two links for one host ID make the relay
        // close one with 4409, and the one it keeps should be the new one.
        drop(inner.relay.take());
        if inner.enabled {
            self.spawn_relay(&mut inner);
        }
        Ok(())
    }

    /// Announce this host on the LAN at `port`, replacing any earlier
    /// announcement. A failure is logged and nothing else: discovery only saves
    /// a phone from typing an address, and the listener works without it.
    fn advertise(&self, inner: &mut Inner, port: u16) {
        // The old records go first, so a browser never sees two ports at once.
        inner.advertiser = None;
        let Some(host) = self.host.as_ref().filter(|_| inner.discovery) else {
            return;
        };
        match discovery::Advertiser::start(
            host.public_bytes(),
            &host.public_base64(),
            &machine_name(),
            port,
        ) {
            Ok(advertiser) => inner.advertiser = Some(advertiser),
            Err(e) => tracing::warn!(error = %e, "remote: not announced on the local network"),
        }
    }

    /// Start the host link if remote access is on, a URL is set and no link is
    /// running. Called from every place that changes one of those three.
    ///
    /// Must run inside the async runtime, like `start`.
    fn spawn_relay(self: &Arc<Self>, inner: &mut Inner) {
        if !inner.enabled || inner.relay.is_some() {
            return;
        }
        let Some(url) = inner.relay_url.clone() else {
            return;
        };
        inner.relay = Some(RelayLink::spawn(self.clone(), url, inner.relay_timing));
    }

    pub fn status(&self) -> RemoteStatus {
        // Settings polls this, so it doubles as the retry point for a device
        // store write that failed earlier (see `DeviceStore::flush`).
        self.devices.flush();
        let inner = self.inner.lock();
        let connected = self.sessions.connected_devices();
        RemoteStatus {
            enabled: inner.enabled,
            listening: inner.server.is_some(),
            port: inner.server.as_ref().map_or(inner.port, |h| h.port),
            name: machine_name(),
            host_id: self.host_id(),
            addresses: candidate_addresses(),
            relay: match inner.relay.as_ref() {
                Some(link) => {
                    let (state, error) = link.snapshot();
                    RelayStatus {
                        url: inner.relay_url.clone(),
                        state,
                        error,
                    }
                }
                // No link: either no URL, or remote access is off. The URL is
                // still reported, so the pane can show what is configured.
                None => RelayStatus::off(inner.relay_url.clone()),
            },
            devices: self
                .devices
                .list()
                .into_iter()
                .map(|d| RemoteDevice {
                    connected: connected.contains(&d.device_id),
                    push_enabled: d.push_target().is_some(),
                    device_id: d.device_id,
                    name: d.name,
                    platform: d.platform,
                    created_at: d.created_at,
                    last_seen_at: d.last_seen_at,
                    scopes: d.scopes,
                })
                .collect(),
            // Both are "the remote dir is unusable", and either one blocks
            // pairing. The device store's is reported first because it is the
            // retryable one.
            error: self
                .devices
                .storage_error()
                .or_else(|| self.host_error.clone()),
            pair_request: self.prompts.current(),
        }
    }

    /// Mint a pairing token and the `fletch://pair` deep link that carries it.
    ///
    /// `preset` names the access the code grants (`dispatch::preset_scopes`);
    /// `None` is `full`, which is what every pairing granted before presets
    /// existed. An unknown name is refused rather than narrowed or widened —
    /// guessing here would hand out access nobody asked for.
    pub fn begin_pairing(&self, preset: Option<&str>) -> Result<PairingInvite> {
        let (preset, scopes) = pairing_preset(preset)?;
        let minted = self.pairing.mint(&scopes);
        let host = host_info();
        let (port, relay_url) = {
            let inner = self.inner.lock();
            (
                inner.server.as_ref().map_or(inner.port, |h| h.port),
                inner.relay_url.clone(),
            )
        };
        let addr = candidate_addresses()
            .into_iter()
            .next()
            .unwrap_or_else(|| "127.0.0.1".to_string());
        // `host` is the identity (the public key) and `addr` merely the best
        // way to reach it right now — which is what lets the relay add other
        // ways later without changing who the phone thinks it is talking to.
        // The colon in `addr` is left literal, as the doc writes it; the values
        // around it are an IPv4 literal, a port, an 8-character code and a
        // machine name.
        // `relay` is present only when one is configured, and the phone dials
        // it only after `addr` fails — the same host key authenticates both
        // paths, so which one the phone lands on changes nothing above the
        // transport.
        let relay = relay_url
            .map(|url| format!("&relay={}", urlencode(&url)))
            .unwrap_or_default();
        let url = format!(
            "fletch://pair?host={}&addr={}:{}{}&token={}&name={}",
            urlencode(&self.host_id()),
            urlencode(&addr),
            port,
            relay,
            urlencode(&minted.token),
            urlencode(&host.name),
        );
        Ok(PairingInvite {
            token: minted.token,
            url,
            expires_at: minted.expires_at.to_rfc3339(),
            preset: preset.to_string(),
            scopes: minted
                .scopes
                .iter()
                .map(|s| s.as_str().to_string())
                .collect(),
        })
    }

    /// Redeem a pairing: record the device under the key its handshake proved,
    /// with the scopes the code carried, and hang up on its *existing*
    /// connections if that changed what it may do.
    ///
    /// The hang-up is the other half of "the stored record is the only
    /// authority". Per-frame checks already read the record, so a narrowed
    /// device cannot act beyond its new scopes — but its live connection would
    /// still be holding the descriptor it was handed at `hello`, and a client
    /// gating on a stale `protocol.ops` would keep *offering* actions that now
    /// come back `forbidden`. Closing makes it reconnect and be told.
    ///
    /// Record first, socket second, exactly as [`Self::revoke_device`] does, and
    /// for the same reason: in that order there is no interleaving that leaves a
    /// connection running on the scopes the record no longer grants.
    ///
    /// Unchanged scopes close nothing: re-scanning a Full code on a Full device
    /// (a lapsed code, a reinstall) is the common case and must not kick the
    /// phone off. The connection doing the pairing is not affected either way —
    /// it binds to the device only after this returns.
    ///
    /// The read and the write are two lock acquisitions, so two `pair` frames
    /// racing on one device key could in principle both see "unchanged" and
    /// close nothing. That is a stale *descriptor* on a live socket, never stale
    /// *authority*: every frame is authorized against the stored record (see
    /// `server::read_loop`), so the device still cannot act beyond its new
    /// scopes, and the next reconnect corrects the descriptor.
    pub(super) fn pair_device(
        &self,
        name: &str,
        platform: &str,
        public_key: &[u8; 32],
        scopes: &[Scope],
    ) -> Result<DeviceRecord> {
        let before = self.devices.find_by_key(public_key).map(|d| d.scope_set());
        let record = self.devices.register(name, platform, public_key, scopes)?;
        if before.is_some_and(|before| before != record.scope_set()) {
            tracing::info!(
                device = %record.name,
                "remote: re-paired with different access; closing its live connections"
            );
            self.sessions
                .close_device(&record.device_id, CLOSE_REPAIRED);
        }
        Ok(record)
    }

    /// Authorize a device by its public key, with no pairing code: the host's
    /// operator vouches for it (`fletch-host devices add`) where a pairing
    /// vouches with a code the operator handed out. `public_key` is the
    /// device's Noise static key as the protocol writes it (base64url without
    /// padding, 43 characters), `preset` its access as [`Self::begin_pairing`]
    /// reads one, and a blank name or platform is recorded as a pairing device
    /// that gives none is.
    ///
    /// A key already on file is left exactly as it is, name, platform and
    /// access included, and answered with `true`: changing a device's access
    /// is a revoke and a new authorization, as it is for pairing. A new key is
    /// recorded as [`Self::pair_device`] records a paired one, and answered
    /// with `false`.
    pub fn authorize_device(
        &self,
        public_key: &str,
        name: Option<&str>,
        platform: Option<&str>,
        preset: Option<&str>,
    ) -> Result<(DeviceRecord, bool)> {
        let public_key = public_key.trim();
        let key = secure::pairing::decode(public_key, "the key").map_err(|_| {
            Error::Other(format!(
                "{public_key:?} is not a device's public key: expected 43 characters of \
                 base64url, without padding"
            ))
        })?;
        let (_, scopes) = pairing_preset(preset)?;
        if let Some(existing) = self.devices.find_by_key(&key) {
            return Ok((existing, true));
        }
        let given = |value: Option<&str>, otherwise: &str| {
            value
                .map(str::trim)
                .filter(|v| !v.is_empty())
                .unwrap_or(otherwise)
                .to_string()
        };
        let record = self.pair_device(
            &given(name, server::UNNAMED_DEVICE),
            &given(platform, server::UNKNOWN_PLATFORM),
            &key,
            &scopes,
        )?;
        Ok((record, false))
    }

    /// Revoke a device and hang up on it.
    ///
    /// Record first, socket second: in that order a connection that is
    /// authenticating right now either fails `find_by_key`, or registers itself
    /// and then finds itself gone from the store (see `server::read_loop`) —
    /// there is no interleaving that leaves an authorized socket behind.
    ///
    /// The hang-up does not depend on the disk write. The in-memory record
    /// is gone the moment `revoke` returns, whether or not `devices.json` could
    /// be rewritten, so the live socket is closed either way and only then is
    /// a persistence error reported. That error is also kept on the store
    /// (`RemoteStatus.error`) and the write is retried from `status` until it
    /// lands, so the on-disk record does not quietly outlive the revoke.
    pub fn revoke_device(&self, device_id: &str) -> Result<bool> {
        let persisted = self.devices.revoke(device_id);
        self.sessions.close_device(device_id, CLOSE_REVOKED);
        persisted
    }

    /// Private to this module tree: only `server` registers sessions, and only
    /// through the guard.
    fn sessions(&self) -> &Arc<Sessions> {
        &self.sessions
    }

    pub(super) fn subscribe(&self) -> broadcast::Receiver<Arc<str>> {
        self.events.subscribe()
    }

    pub(super) async fn dispatch(&self, op: &str, args: Value) -> DispatchResult {
        self.dispatch.dispatch(op, args).await
    }

    /// Put one NOTIFY frame on the host link. `false` when there is no link —
    /// push only exists off-LAN, and a phone on the LAN is either connected
    /// (and already sees the events) or unreachable anyway.
    ///
    /// Never blocks: called from the synchronous event taps that raise the
    /// triggers (see `push`).
    pub(super) fn send_notify(&self, payload: String) -> bool {
        let inner = self.inner.lock();
        inner
            .relay
            .as_ref()
            .is_some_and(|link| link.send_notify(payload))
    }

    /// Fan one engine event out to every authenticated connection.
    ///
    /// The payload is serialized here and spliced into the frame, so the phone
    /// receives byte-identical JSON to the desktop webview: both are handed the
    /// one `Value` the emitter built (see `host::sink::emit`), and Tauri
    /// serializes it exactly this way on its side.
    pub(super) fn forward_event(&self, name: &str, payload: &Value) {
        if self.events.receiver_count() == 0 {
            return;
        }
        // A payload that will not serialize could not have reached the webview
        // either; `null` keeps the frame well-formed rather than dropping it.
        let payload = serde_json::to_string(payload).unwrap_or_else(|_| "null".to_string());
        let name = serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_string());
        let frame = format!("{{\"event\":{name},\"payload\":{payload}}}");
        // An event no peer could take is dropped here, once, rather than by
        // every connection's forwarder (which still drops what is too big for
        // a peer without fragmentation; see `server::MAX_OUTBOUND_FRAME_BYTES`).
        // Delivery is best effort by contract, and the turn-end refetch carries
        // what the event would have.
        if frame.len() > server::MAX_OUTBOUND_FRAME_BYTES {
            tracing::warn!(
                event = %name,
                bytes = frame.len(),
                "remote: an event is over the frame cap and was dropped"
            );
            return;
        }
        let _ = self.events.send(Arc::from(frame));
    }
}

/// Every IPv4 address a phone could dial this host on, best candidate first:
/// RFC1918 LAN addresses, then everything else routable (which is where a
/// Tailscale 100.64/10 address lands). Loopback and link-local are dropped —
/// neither reaches a phone.
pub fn candidate_addresses() -> Vec<String> {
    let Ok(ifaces) = if_addrs::get_if_addrs() else {
        return Vec::new();
    };
    let mut addrs: Vec<Ipv4Addr> = ifaces
        .into_iter()
        .filter_map(|i| match i.ip() {
            std::net::IpAddr::V4(v4) => Some(v4),
            std::net::IpAddr::V6(_) => None,
        })
        .filter(|v4| !v4.is_loopback() && !v4.is_link_local() && !v4.is_unspecified())
        .collect();
    addrs.sort();
    addrs.dedup();
    addrs.sort_by_key(|v4| !v4.is_private());
    addrs.into_iter().map(|v4| v4.to_string()).collect()
}

/// The name this host answers to, when the host was started with one
/// (`fletch-host serve --name`). Set once, before the listener starts, and never
/// persisted: it is a property of this run, like the port the CLI was given.
static NAME_OVERRIDE: std::sync::OnceLock<String> = std::sync::OnceLock::new();

/// Override the name a device sees, instead of asking the machine for it. A
/// blank name is ignored; a second call keeps the first.
pub fn set_name_override(name: &str) {
    let name = name.trim();
    if name.is_empty() {
        return;
    }
    let _ = NAME_OVERRIDE.set(name.to_string());
}

/// Host identity for the pairing URL and the `hello` result.
pub fn host_info() -> HostInfo {
    HostInfo {
        name: machine_name(),
        app_version: env!("CARGO_PKG_VERSION").to_string(),
        os: std::env::consts::OS.to_string(),
    }
}

/// What this host answers, as the `pair` and `hello` results report it
/// (docs/remote-protocol.md, "Compatibility"). Read off the two allowlists that
/// already define the wire surface, so a name can only appear here by being
/// reachable.
pub fn protocol_descriptor() -> Protocol {
    protocol_descriptor_for(&dispatch::Scope::ALL)
}

/// Every named behaviour this host has beyond its ops and events: what an
/// existing op does now that it did not always do, so a client cannot read it
/// off the op list.
pub const FEATURES: &[&str] = &[crate::review::engine::FEATURE_BUILT_IN];

/// The descriptor as one *device* sees it: `ops` narrowed to what its pairing
/// scopes reach, everything else unchanged. This is what makes the scope gate
/// free on the client — a phone or desktop already hides an op the host does not
/// advertise, and now "does not advertise" also covers "not for this device".
///
/// The session ops are in every device's descriptor: they act on the calling
/// device's own record (see [`dispatch::SESSION_OPS`]).
pub fn protocol_descriptor_for(scopes: &[dispatch::Scope]) -> Protocol {
    Protocol {
        version: PROTOCOL_VERSION,
        ops: [dispatch::ops_for(scopes), dispatch::SESSION_OPS.to_vec()].concat(),
        events: events::FORWARDED_EVENTS.to_vec(),
        features: FEATURES.to_vec(),
    }
}

/// The name a user would recognize in a device list. On macOS that is the
/// Sharing pane's Computer Name ("Alex's MacBook Pro"), not the DNS hostname
/// ("Alexs-MacBook-Pro.local"), so `scutil` is asked first. Cold path — called
/// only when pairing, when a device says `hello`, and on a status read (the
/// Settings pane's 4 s poll). Not cached: the user can rename the machine while
/// the app runs, and one `scutil` is cheaper than a name that has gone stale.
fn machine_name() -> String {
    if let Some(name) = NAME_OVERRIDE.get() {
        return name.clone();
    }
    let candidates: &[(&str, &[&str])] = if cfg!(target_os = "macos") {
        &[("scutil", &["--get", "ComputerName"]), ("hostname", &[])]
    } else {
        &[("hostname", &[])]
    };
    for (bin, args) in candidates {
        if let Ok(out) = std::process::Command::new(bin).args(*args).output() {
            let name = String::from_utf8_lossy(&out.stdout).trim().to_string();
            if out.status.success() && !name.is_empty() {
                return name;
            }
        }
    }
    "Fletch host".to_string()
}

/// Percent-encode a query-string value. Deliberately tiny: the only values
/// encoded here are an IPv4 literal, an 8-character token and a machine name,
/// so an allowlist of unreserved characters is the whole rule.
fn urlencode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(*byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}
