//! Anonymous product telemetry.
//!
//! A single, process-global path for usage events (`app_opened`,
//! `agent_spawned`, `pr_opened`, …), so there is exactly one identity and one
//! consent gate. Events are sent fire-and-forget to PostHog's capture endpoint:
//! our events are low-frequency, so a per-event request is simpler than a
//! batching/queueing layer and good enough — if the network is down the event
//! is just dropped, which is acceptable for usage analytics.
//!
//! Disabled (no-op) unless a PostHog project key is baked in at build time via
//! `QUORUM_POSTHOG_KEY`, mirroring the Sentry DSN — dev and unconfigured builds
//! send nothing. Identity (see [`Identity`]) is a random UUID: derived from
//! nothing, so it says nothing about the machine or the person and nobody else
//! can recompute it. It lives in a file under `~/.fletch`
//! ([`distinct_id_path`]) beside the install date ([`installed_at_path`])
//! rather than only in the app-data DB, so a reinstall that wipes the app data
//! stays the same PostHog person; deleting `~/.fletch` starts a new one. Event
//! properties carry only categorical values, never paths, repo names, branches,
//! or prompts; a model is named only when it is a public one ([`model_label`]).
//! Every event asks PostHog not to geolocate the sender (`$geoip_disable`).
//!
//! Three things can keep an event from leaving, all checked in [`track`]:
//!
//! * **the opt-out** — the Settings toggle ([`set_enabled`]);
//! * **the environment** — `DO_NOT_TRACK` or `FLETCH_DO_NOT_TRACK`
//!   ([`env_opt_out`]), which no setting can override;
//! * **the disclosure** — on a fresh install events are held in memory until
//!   the user has left the welcome screen that discloses them
//!   ([`mark_disclosed`]), and are dropped if they opted out there or quit
//!   first.
//!
//! Besides the events callers raise, [`start_heartbeat`] sends `app_heartbeat`
//! once per UTC day the app stays running after the day it was opened, so a
//! machine that keeps Fletch open for a week still shows up on each of those
//! days.
//!
//! **One documented carve-out**, [`send_now`]: user-submitted feedback (see
//! `commands::submit_feedback`). It rides this pipeline because it's the same
//! transport, but it ignores the consent gate, awaits its result, and may carry
//! free text the user typed — including a contact email they chose to leave in
//! the field. That's an explicit Send press with a stated destination, not
//! passive analytics, so the consent flag (which governs *usage* tracking) must
//! not silence it. Because it is sent regardless of the opt-out, it carries
//! none of the install's identity: a throwaway random id per submission, no
//! `days_since_install`, and `$process_person_profile: false` so PostHog keeps
//! it a personless event. Nothing here calls `$identify`, so the email is one
//! event property and never a person profile.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::OnceLock;
use std::time::Duration;

use chrono::{DateTime, NaiveDate, Utc};
use parking_lot::Mutex;
use rusqlite::Connection;
use serde_json::{json, Map, Value};
use tokio::sync::Notify;
use tokio::time::MissedTickBehavior;

use crate::database;

mod model;
pub use model::model_label;

static TELEMETRY: OnceLock<Telemetry> = OnceLock::new();

/// `settings` key mirroring the PostHog `distinct_id` (see [`Identity::load`]).
pub const DISTINCT_ID_KEY: &str = "telemetry_distinct_id";

/// A file of Fletch's own state under `~/.fletch` (`~/.fletch/dev` in a debug
/// build). Under the Fletch-owned root rather than the app-data dir on
/// purpose: an uninstaller that sweeps `~/Library/Application Support/<bundle>`
/// leaves `~/.fletch` alone, so what is kept here survives a reinstall. `None`
/// only when there is no home directory to put it in.
fn state_file(leaf: &str) -> Option<PathBuf> {
    Some(
        dirs::home_dir()?
            .join(".fletch")
            .join(crate::build_state_subpath(leaf)),
    )
}

/// Where the install's random id lives: `~/.fletch/telemetry_id`, one UUID.
/// Deleting it (with the app data) is how a user starts over as a new person.
pub fn distinct_id_path() -> Option<PathBuf> {
    state_file("telemetry_id")
}

/// Where the install date lives: `~/.fletch/installed_at`, one RFC 3339
/// timestamp, so the day count survives the same reinstall the id does.
pub fn installed_at_path() -> Option<PathBuf> {
    state_file("installed_at")
}

/// Who this install is to PostHog: the `distinct_id` every event carries, and
/// when the install was first seen, from which every event's
/// `days_since_install` is computed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Identity {
    pub distinct_id: String,
    pub installed_at: DateTime<Utc>,
}

impl Identity {
    /// Read the identity, minting and persisting whatever is missing.
    ///
    /// The `distinct_id` is a random UUID kept in two places: `id_file`, which
    /// survives a reinstall, and `settings`, which holds it where the file
    /// cannot be written. The file wins; either restores the other.
    ///
    /// Only a UUID is accepted from either. Releases 0.8.x stored a hash of
    /// the OS machine id here: that is not a UUID, so such an install mints a
    /// fresh random id and the hash is overwritten and never sent again. The
    /// two are deliberately not linked on PostHog — an alias would tie the new
    /// id to the hardware for good — so that install reads as a new person
    /// from here on, with its true age still on every event as
    /// `days_since_install`.
    ///
    /// `installed_at` falls back to the birth time of `db_path` for installs
    /// that predate the file — the DB is created on first launch, so on a
    /// filesystem that records one, that is the install date — and to now
    /// elsewhere. A file that cannot be written is not an error: the next
    /// launch derives the same value again.
    pub fn load(
        conn: &Connection,
        db_path: &Path,
        id_file: &Path,
        installed_at_file: &Path,
    ) -> Self {
        let on_file = read_random_id(id_file);
        let stored = database::get_setting(conn, DISTINCT_ID_KEY);
        let distinct_id = on_file
            .clone()
            .or_else(|| stored.as_deref().and_then(as_random_id))
            .unwrap_or_else(|| uuid::Uuid::new_v4().to_string());
        if on_file.as_deref() != Some(distinct_id.as_str()) {
            write_state(id_file, &distinct_id);
        }
        if stored.as_deref() != Some(distinct_id.as_str()) {
            let _ = database::set_setting(conn, DISTINCT_ID_KEY, &distinct_id);
        }

        let installed_at = match std::fs::read_to_string(installed_at_file)
            .ok()
            .and_then(|s| DateTime::parse_from_rfc3339(s.trim()).ok())
        {
            Some(t) => t.with_timezone(&Utc),
            None => {
                let born = std::fs::metadata(db_path)
                    .and_then(|m| m.created())
                    .map(DateTime::<Utc>::from)
                    .unwrap_or_else(|_| Utc::now());
                write_state(installed_at_file, &born.to_rfc3339());
                born
            }
        };
        Self {
            distinct_id,
            installed_at,
        }
    }
}

/// `value` as an install id, if it is one: a UUID, in its canonical form.
/// Anything else — notably the machine-id hash older releases stored — is not.
fn as_random_id(value: &str) -> Option<String> {
    uuid::Uuid::parse_str(value.trim())
        .ok()
        .map(|id| id.to_string())
}

fn read_random_id(file: &Path) -> Option<String> {
    as_random_id(&std::fs::read_to_string(file).ok()?)
}

/// Write one line of state, creating the directory. Best-effort: every reader
/// has a fallback for a file that is not there.
fn write_state(file: &Path, value: &str) {
    if let Some(parent) = file.parent() {
        let _ = std::fs::create_dir_all(parent);
    }
    let _ = std::fs::write(file, format!("{value}\n"));
}

/// Whether the environment asks for nothing to be reported: `DO_NOT_TRACK`
/// (the cross-tool convention) or `FLETCH_DO_NOT_TRACK`, set to anything but
/// empty, `0` or `false`. It covers usage events and crash reports alike, and
/// wins over the Settings toggles — it can turn reporting off, never on.
pub fn env_opt_out() -> bool {
    ["DO_NOT_TRACK", "FLETCH_DO_NOT_TRACK"]
        .iter()
        .any(|name| std::env::var(name).is_ok_and(|value| asks_not_to_track(&value)))
}

fn asks_not_to_track(value: &str) -> bool {
    let value = value.trim();
    !(value.is_empty() || value == "0" || value.eq_ignore_ascii_case("false"))
}

/// How often the heartbeat loop looks at the calendar. Coarse on purpose: the
/// event is per day, and a laptop that slept through the boundary sends on the
/// first tick after it wakes.
const HEARTBEAT_POLL: Duration = Duration::from_secs(15 * 60);

/// Start sending `app_heartbeat` once per UTC day the app stays running, from
/// the day after the one it was started on (that day already has its
/// `app_opened`). Idempotent; a no-op in an unconfigured build.
///
/// Its events go through [`track`] like any other, so on a fresh install they
/// are held for the disclosure with the rest.
pub fn start_heartbeat() {
    static STARTED: AtomicBool = AtomicBool::new(false);
    if STARTED.swap(true, Ordering::SeqCst) || TELEMETRY.get().is_none() {
        return;
    }
    crate::host::spawn(async move {
        let mut last_sent = Utc::now().date_naive();
        let mut ticks = tokio::time::interval(HEARTBEAT_POLL);
        ticks.set_missed_tick_behavior(MissedTickBehavior::Delay);
        // An `interval`'s first tick completes at once.
        ticks.tick().await;
        loop {
            ticks.tick().await;
            let today = Utc::now().date_naive();
            if heartbeat_due(last_sent, today) {
                last_sent = today;
                track("app_heartbeat", json!({}));
            }
        }
    });
}

/// A heartbeat goes out the first time the loop sees a day other than the one
/// it last sent (or started) on.
fn heartbeat_due(last_sent: NaiveDate, today: NaiveDate) -> bool {
    today != last_sent
}

/// Whole days between the install and `now`, never negative (a clock set back
/// past the install date reads as day 0 rather than as nonsense).
fn days_since(installed_at: DateTime<Utc>, now: DateTime<Utc>) -> i64 {
    (now - installed_at).num_days().max(0)
}

struct Telemetry {
    api_key: &'static str,
    capture_url: String,
    distinct_id: String,
    installed_at: DateTime<Utc>,
    /// Properties attached to every event (app version, channel, os, arch).
    super_props: Map<String, Value>,
    enabled: AtomicBool,
    /// Events raised before the disclosure was passed, oldest first; `None`
    /// once it has been ([`mark_disclosed`]) and events go straight out.
    held: Mutex<Option<Vec<Value>>>,
    client: reqwest::Client,
    /// Count of send tasks still in flight, so `flush` can wait for them on
    /// shutdown instead of letting the runtime cancel them mid-request.
    inflight: AtomicUsize,
    /// Notified whenever `inflight` drops back to zero.
    idle: Notify,
}

/// PostHog project (capture) key, baked in at build time. Empty/unset disables
/// telemetry entirely. Project keys are write-only and safe to ship.
fn api_key() -> Option<&'static str> {
    option_env!("QUORUM_POSTHOG_KEY").filter(|s| !s.is_empty())
}

/// PostHog ingestion host; overrideable for self-hosted instances.
fn host() -> &'static str {
    match option_env!("QUORUM_POSTHOG_HOST") {
        Some(h) if !h.is_empty() => h,
        _ => "https://us.i.posthog.com",
    }
}

/// The OS release, e.g. "15.1" on macOS — `os` alone says only "macos", and
/// which releases people install onto is what decides what the app may
/// depend on. Best-effort and categorical: a version string, never a host
/// name or anything else `sw_vers` could say.
fn os_version() -> Option<String> {
    if cfg!(target_os = "macos") {
        let out = std::process::Command::new("sw_vers")
            .arg("-productVersion")
            .output()
            .ok()?;
        let v = String::from_utf8_lossy(&out.stdout).trim().to_string();
        return (out.status.success() && !v.is_empty()).then_some(v);
    }
    None
}

/// Initialize the global pipeline. No-op when no PostHog key is baked in, or if
/// already initialized. `identity` is the install's persisted [`Identity`];
/// `enabled` is the persisted opt-out consent flag. Events are held until
/// [`mark_disclosed`], which an install that is already past its onboarding
/// calls right away.
pub fn init(identity: Identity, enabled: bool, version: String) {
    let Some(api_key) = api_key() else { return };
    let Identity {
        distinct_id,
        installed_at,
    } = identity;

    let mut super_props = Map::new();
    super_props.insert("app_version".into(), json!(version));
    super_props.insert(
        "app_channel".into(),
        json!(if cfg!(debug_assertions) {
            "dev"
        } else {
            "release"
        }),
    );
    super_props.insert("os".into(), json!(std::env::consts::OS));
    super_props.insert("arch".into(), json!(std::env::consts::ARCH));
    if let Some(v) = os_version() {
        super_props.insert("os_version".into(), json!(v));
    }
    // The request's address is all PostHog could place the sender by; tell it
    // not to. (Whether the address itself is stored is a project setting.)
    super_props.insert("$geoip_disable".into(), json!(true));

    let _ = TELEMETRY.set(Telemetry {
        api_key,
        capture_url: format!("{}/capture/", host().trim_end_matches('/')),
        distinct_id,
        installed_at,
        super_props,
        enabled: AtomicBool::new(enabled && !env_opt_out()),
        held: Mutex::new(Some(Vec::new())),
        client: reqwest::Client::new(),
        inflight: AtomicUsize::new(0),
        idle: Notify::new(),
    });
}

/// The capture body for one usage event: the super-props plus the install's
/// identity and age, overlaid with the caller's props (so a caller can override
/// a super-prop).
///
/// `days_since_install` is computed per event rather than once at `init`: a
/// desktop app stays open for days, and an event on day 3 of a launch that
/// happened on day 0 should say 3.
fn build_body(tel: &Telemetry, event: &str, props: Value) -> Value {
    let mut properties = Map::new();
    properties.insert(
        "days_since_install".into(),
        json!(days_since(tel.installed_at, Utc::now())),
    );
    if let Some(obj) = props.as_object() {
        properties.extend(obj.clone());
    }
    body_as(tel, &tel.distinct_id, event, properties)
}

/// The capture body for a feedback submission: the super-props and the
/// caller's props under a **throwaway** identity. A fresh random id per
/// submission, never the install's own id, and no `days_since_install`;
/// `$process_person_profile: false` tells PostHog to keep it a personless event
/// rather than mint a person for the id. Feedback is sent regardless of the
/// analytics opt-out, so it must carry nothing that could identify the install
/// or tie the message to its usage history — the modal promises the app version
/// and platform, nothing else.
fn feedback_body(tel: &Telemetry, event: &str, props: Value) -> Value {
    let mut properties = Map::new();
    properties.insert("$process_person_profile".into(), json!(false));
    if let Some(obj) = props.as_object() {
        properties.extend(obj.clone());
    }
    body_as(tel, &uuid::Uuid::new_v4().to_string(), event, properties)
}

/// One capture body: the super-props, `distinct_id`, then `properties` on top.
fn body_as(
    tel: &Telemetry,
    distinct_id: &str,
    event: &str,
    properties: Map<String, Value>,
) -> Value {
    let mut all = tel.super_props.clone();
    all.insert("distinct_id".into(), json!(distinct_id));
    all.extend(properties);
    json!({
        "api_key": tel.api_key,
        "event": event,
        "properties": Value::Object(all),
    })
}

/// Keeps the in-flight counter honest across both send paths. Registering
/// happens on the caller's thread — before any `spawn` — so a `flush` racing a
/// `track` always sees the send; the decrement rides `Drop`, so a task cancelled
/// during runtime teardown still releases its slot.
struct InflightGuard(&'static Telemetry);

impl InflightGuard {
    fn register(tel: &'static Telemetry) -> Self {
        tel.inflight.fetch_add(1, Ordering::SeqCst);
        Self(tel)
    }
}

impl Drop for InflightGuard {
    fn drop(&mut self) {
        if self.0.inflight.fetch_sub(1, Ordering::SeqCst) == 1 {
            // `notify_one`, not `notify_waiters`: it stores a permit when no
            // waiter is registered yet, so a `flush` that completes its counter
            // check just before this fires still wakes on its next `.await`
            // instead of stalling until the timeout. Safe because there is at
            // most one flush caller (app exit).
            self.0.idle.notify_one();
        }
    }
}

/// POST one capture body. Non-2xx is an error, not a silent success — the only
/// caller that surfaces it is [`send_now`], but `track` logs it too.
async fn post(tel: &Telemetry, body: Value) -> Result<(), String> {
    // `Client` is internally ref-counted, so cloning just shares the pool.
    let response = tel
        .client
        .clone()
        .post(&tel.capture_url)
        .json(&body)
        .timeout(Duration::from_secs(10))
        .send()
        .await
        .map_err(|e| format!("request failed: {e}"))?;
    let status = response.status();
    if status.is_success() {
        Ok(())
    } else {
        Err(format!("capture endpoint returned {status}"))
    }
}

/// Whether [`track`] would send anything right now: a key is baked in and
/// consent is on. For callers whose event costs something to assemble (a
/// subprocess, a DB read) — skip the work when it would only be dropped.
pub fn is_enabled() -> bool {
    TELEMETRY
        .get()
        .is_some_and(|tel| tel.enabled.load(Ordering::Relaxed))
}

/// The most events kept while the disclosure is pending. Onboarding raises a
/// handful; the cap only bounds an app left on its welcome screen for weeks.
const MAX_HELD: usize = 64;

impl Telemetry {
    /// Keep `body` back while the disclosure is pending. Returns it when it may
    /// go out now.
    fn hold(&self, body: Value) -> Option<Value> {
        match self.held.lock().as_mut() {
            Some(queue) => {
                if queue.len() < MAX_HELD {
                    queue.push(body);
                }
                None
            }
            None => Some(body),
        }
    }

    /// Stop holding. Returns what was held, oldest first — nothing if consent
    /// was withdrawn in the meantime, or on any call after the first.
    fn release(&self) -> Vec<Value> {
        let held = self.held.lock().take().unwrap_or_default();
        if self.enabled.load(Ordering::Relaxed) {
            held
        } else {
            Vec::new()
        }
    }
}

/// POST `bodies` in order, off the caller's thread. One task for the lot, so
/// events released together arrive in the order they were raised.
fn send(tel: &'static Telemetry, bodies: Vec<Value>) {
    if bodies.is_empty() {
        return;
    }
    let guard = InflightGuard::register(tel);
    crate::host::spawn(async move {
        let _guard = guard;
        for body in bodies {
            if let Err(e) = post(tel, body).await {
                tracing::debug!(error = %e, "telemetry: send failed");
            }
        }
    });
}

/// Record an event. No-op when telemetry is uninitialized or consent is off;
/// held, not sent, until the disclosure has been passed. Sends fire-and-forget
/// so the caller never blocks on the network.
pub fn track(event: &str, props: Value) {
    let Some(tel) = TELEMETRY.get() else { return };
    if !tel.enabled.load(Ordering::Relaxed) {
        return;
    }
    if let Some(body) = tel.hold(build_body(tel, event, props)) {
        send(tel, vec![body]);
    }
}

/// The user has been told what is sent and how to turn it off: release what
/// was held and send from here on. Called at launch for an install that
/// finished its onboarding, and when a fresh install leaves the welcome screen.
/// Idempotent.
pub fn mark_disclosed() {
    if let Some(tel) = TELEMETRY.get() {
        send(tel, tel.release());
    }
}

/// Send an event the user explicitly asked to send (feedback), awaiting the
/// result so the UI can report success or failure instead of pretending.
///
/// Deliberately **ignores the consent flag** — see the carve-out in this
/// module's docs. Still hard-gated on a baked-in PostHog key: an unconfigured
/// build has nowhere to send, and says so rather than swallowing the message.
pub async fn send_now(event: &str, props: Value) -> Result<(), String> {
    let Some(tel) = TELEMETRY.get() else {
        return Err("this build has no feedback endpoint configured".into());
    };
    let _guard = InflightGuard::register(tel);
    post(tel, feedback_body(tel, event, props)).await
}

/// Wait up to `timeout` for in-flight sends to drain. Called on app exit so the
/// last few events (e.g. one fired right before quit) aren't cancelled when the
/// async runtime tears down — the same shutdown courtesy PostHog's own SDKs
/// extend. Best-effort: anything still outstanding past the deadline is dropped.
pub async fn flush(timeout: Duration) {
    let Some(tel) = TELEMETRY.get() else { return };
    let _ = tokio::time::timeout(timeout, async {
        loop {
            if tel.inflight.load(Ordering::SeqCst) == 0 {
                break;
            }
            // A task draining to zero between this check and the await isn't
            // lost: `notify_one` leaves a permit, so this returns immediately
            // and the next iteration sees the counter at zero.
            tel.idle.notified().await;
        }
    })
    .await;
}

/// Flip consent live (from the settings toggle). Takes effect on the next
/// `track`; events still held for the disclosure are dropped at release if
/// consent is off by then. The environment's opt-out is not the toggle's to
/// undo.
pub fn set_enabled(enabled: bool) {
    if let Some(tel) = TELEMETRY.get() {
        tel.enabled
            .store(enabled && !env_opt_out(), Ordering::Relaxed);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use chrono::TimeDelta;

    fn test_db() -> (
        tempfile::TempDir,
        std::sync::Arc<parking_lot::Mutex<Connection>>,
    ) {
        let dir = tempfile::tempdir().unwrap();
        let db = database::init(dir.path()).unwrap();
        (dir, db)
    }

    fn telemetry(installed_at: DateTime<Utc>) -> Telemetry {
        Telemetry {
            api_key: "key",
            capture_url: "http://localhost/capture/".into(),
            distinct_id: "person".into(),
            installed_at,
            super_props: Map::new(),
            enabled: AtomicBool::new(true),
            held: Mutex::new(Some(Vec::new())),
            client: reqwest::Client::new(),
            inflight: AtomicUsize::new(0),
            idle: Notify::new(),
        }
    }

    /// The state files as the app lays them out: a sibling tree of the DB,
    /// nested the way `~/.fletch/dev/…` is so the parent has to be created.
    fn state(dir: &Path, leaf: &str) -> PathBuf {
        dir.join("fletch").join("dev").join(leaf)
    }

    fn stamp(dir: &Path) -> PathBuf {
        state(dir, "installed_at")
    }

    fn id_file(dir: &Path) -> PathBuf {
        state(dir, "telemetry_id")
    }

    fn load(dir: &Path, db: &Connection) -> Identity {
        Identity::load(
            db,
            &dir.join(database::DB_FILENAME),
            &id_file(dir),
            &stamp(dir),
        )
    }

    /// A fresh install mints a random id and keeps it in the file and in
    /// `settings`; every later launch reads the same one back.
    #[test]
    fn a_fresh_install_mints_a_random_id_and_keeps_it() {
        let (dir, db) = test_db();
        let first = load(dir.path(), &db.lock());
        uuid::Uuid::parse_str(&first.distinct_id).expect("a random UUID");
        assert_eq!(
            std::fs::read_to_string(id_file(dir.path())).unwrap().trim(),
            first.distinct_id
        );
        assert_eq!(
            database::get_setting(&db.lock(), DISTINCT_ID_KEY).as_deref(),
            Some(first.distinct_id.as_str())
        );
        assert_eq!(load(dir.path(), &db.lock()), first);

        // Nothing ties the id to the machine: another install here differs.
        let (other, other_db) = test_db();
        assert_ne!(
            load(other.path(), &other_db.lock()).distinct_id,
            first.distinct_id
        );
    }

    /// The reinstall: the app data (and its DB) is gone, `~/.fletch` is not.
    /// The install is the same person, and the new DB learns the id.
    #[test]
    fn the_id_survives_a_wiped_db() {
        let (dir, db) = test_db();
        let first = load(dir.path(), &db.lock());

        let (dir2, db2) = test_db();
        let again = Identity::load(
            &db2.lock(),
            &dir2.path().join(database::DB_FILENAME),
            &id_file(dir.path()),
            &stamp(dir.path()),
        );
        assert_eq!(again.distinct_id, first.distinct_id);
        assert_eq!(
            database::get_setting(&db2.lock(), DISTINCT_ID_KEY).as_deref(),
            Some(first.distinct_id.as_str())
        );
    }

    /// An install whose id predates the file keeps it, and the file is written
    /// from it; so does one whose file cannot be written at all.
    #[test]
    fn a_stored_random_id_is_kept_and_restores_the_file() {
        let (dir, db) = test_db();
        let legacy = uuid::Uuid::new_v4().to_string();
        database::set_setting(&db.lock(), DISTINCT_ID_KEY, &legacy).unwrap();
        assert_eq!(load(dir.path(), &db.lock()).distinct_id, legacy);
        assert_eq!(
            std::fs::read_to_string(id_file(dir.path())).unwrap().trim(),
            legacy
        );

        // A path under a *file* cannot be created.
        let (dir2, db2) = test_db();
        let unwritable = dir2.path().join(database::DB_FILENAME).join("telemetry_id");
        let db_path = dir2.path().join(database::DB_FILENAME);
        let first = Identity::load(&db2.lock(), &db_path, &unwritable, &stamp(dir2.path()));
        let second = Identity::load(&db2.lock(), &db_path, &unwritable, &stamp(dir2.path()));
        assert_eq!(second.distinct_id, first.distinct_id);
    }

    /// The machine-id hash older releases stored is not an install id: it is
    /// replaced by a random one, in `settings` too, and never read again.
    #[test]
    fn a_stored_machine_hash_is_replaced_by_a_random_id() {
        let (dir, db) = test_db();
        let hash = "9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        database::set_setting(&db.lock(), DISTINCT_ID_KEY, hash).unwrap();
        let id = load(dir.path(), &db.lock());
        assert_ne!(id.distinct_id, hash);
        uuid::Uuid::parse_str(&id.distinct_id).expect("a random UUID");
        assert_eq!(
            database::get_setting(&db.lock(), DISTINCT_ID_KEY).as_deref(),
            Some(id.distinct_id.as_str())
        );

        // A file holding anything but a UUID is no better.
        std::fs::write(id_file(dir.path()), format!("{hash}\n")).unwrap();
        database::set_setting(&db.lock(), DISTINCT_ID_KEY, hash).unwrap();
        let again = load(dir.path(), &db.lock());
        assert_ne!(again.distinct_id, hash);
        assert_eq!(
            std::fs::read_to_string(id_file(dir.path())).unwrap().trim(),
            again.distinct_id
        );
    }

    #[test]
    fn the_environment_opts_out_on_any_value_but_empty_zero_or_false() {
        for value in ["1", "true", "yes", " 1 "] {
            assert!(asks_not_to_track(value), "{value:?}");
        }
        for value in ["", " ", "0", "false", "FALSE"] {
            assert!(!asks_not_to_track(value), "{value:?}");
        }
    }

    /// Before the disclosure nothing goes out: events queue in order and are
    /// handed back together, once.
    #[test]
    fn events_are_held_until_the_disclosure_and_released_once_in_order() {
        let tel = telemetry(Utc::now());
        assert_eq!(tel.hold(json!("first")), None);
        assert_eq!(tel.hold(json!("second")), None);
        assert_eq!(tel.release(), vec![json!("first"), json!("second")]);
        assert_eq!(tel.release(), Vec::<Value>::new());
        // From here on an event passes straight through.
        assert_eq!(tel.hold(json!("third")), Some(json!("third")));
    }

    /// Opting out on the welcome screen drops what was held rather than
    /// sending it on the way past.
    #[test]
    fn held_events_are_dropped_when_consent_is_off_at_the_disclosure() {
        let tel = telemetry(Utc::now());
        assert_eq!(tel.hold(json!("held")), None);
        tel.enabled.store(false, Ordering::Relaxed);
        assert_eq!(tel.release(), Vec::<Value>::new());
    }

    #[test]
    fn the_hold_is_bounded() {
        let tel = telemetry(Utc::now());
        for n in 0..MAX_HELD + 10 {
            tel.hold(json!(n));
        }
        assert_eq!(tel.release().len(), MAX_HELD);
    }

    /// The install date is minted once, written to the file, and read back
    /// verbatim after that — including by a reinstall with a brand-new DB.
    #[test]
    fn installed_at_is_minted_once_and_survives_a_new_db() {
        let (dir, db) = test_db();
        let db_path = dir.path().join(database::DB_FILENAME);
        let file = stamp(dir.path());
        let before = Utc::now();
        let first = Identity::load(&db.lock(), &db_path, &id_file(dir.path()), &file);
        let after = Utc::now();
        // The DB was just created, so its birth time and "now" agree to within
        // the test's own runtime (a filesystem may round to the second).
        assert!(first.installed_at >= before - TimeDelta::seconds(2));
        assert!(first.installed_at <= after);
        assert_eq!(
            std::fs::read_to_string(&file).unwrap().trim(),
            first.installed_at.to_rfc3339()
        );

        let second = Identity::load(&db.lock(), &db_path, &id_file(dir.path()), &file);
        assert_eq!(second.installed_at, first.installed_at);

        // A reinstall: new DB, same file.
        let (dir2, db2) = test_db();
        let third = Identity::load(
            &db2.lock(),
            &dir2.path().join(database::DB_FILENAME),
            &id_file(dir2.path()),
            &file,
        );
        assert_eq!(third.installed_at, first.installed_at);
    }

    /// A recorded install date wins over the DB file's age.
    #[test]
    fn a_recorded_install_date_is_honoured() {
        let (dir, db) = test_db();
        let file = stamp(dir.path());
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, "2024-03-01T12:00:00+00:00\n").unwrap();
        let id = load(dir.path(), &db.lock());
        assert_eq!(id.installed_at.to_rfc3339(), "2024-03-01T12:00:00+00:00");
    }

    /// A missing DB file (nothing to read a birth time from) and an unwritable
    /// install-date file still yield an install date — now — rather than
    /// failing identity.
    #[test]
    fn missing_db_and_unwritable_file_fall_back_to_now() {
        let (dir, db) = test_db();
        let before = Utc::now();
        // A path under a *file* cannot be created.
        let unwritable = dir.path().join(database::DB_FILENAME).join("installed_at");
        let id = Identity::load(
            &db.lock(),
            &dir.path().join("nope.db"),
            &id_file(dir.path()),
            &unwritable,
        );
        assert!(id.installed_at >= before && id.installed_at <= Utc::now());
    }

    /// Feedback goes out regardless of the opt-out, so it must carry nothing
    /// that identifies the install: a throwaway id that differs per
    /// submission, no install age, and no person profile — on top of the same
    /// super-props and the caller's props as any event.
    #[test]
    fn feedback_carries_a_throwaway_identity_and_no_install_age() {
        let mut tel = telemetry(Utc::now() - TimeDelta::days(7));
        tel.super_props.insert("app_version".into(), json!("1.2.3"));
        let first = feedback_body(&tel, "feedback_submitted", json!({ "message": "hi" }));
        let second = feedback_body(&tel, "feedback_submitted", json!({ "message": "hi" }));
        let props = &first["properties"];
        assert_eq!(first["event"], "feedback_submitted");
        assert_eq!(props["app_version"], "1.2.3");
        assert_eq!(props["message"], "hi");
        assert_eq!(props["$process_person_profile"], false);
        assert!(props.get("days_since_install").is_none());
        let id = props["distinct_id"].as_str().unwrap();
        assert_ne!(id, tel.distinct_id);
        uuid::Uuid::parse_str(id).expect("a random UUID");
        assert_ne!(id, second["properties"]["distinct_id"].as_str().unwrap());
    }

    #[test]
    fn a_heartbeat_is_due_once_the_day_changes() {
        let day = NaiveDate::from_ymd_opt(2026, 10, 22).unwrap();
        assert!(!heartbeat_due(day, day));
        assert!(heartbeat_due(day, day.succ_opt().unwrap()));
    }

    #[test]
    fn days_since_counts_whole_days_and_never_goes_negative() {
        let t0 = Utc::now();
        assert_eq!(days_since(t0, t0), 0);
        assert_eq!(days_since(t0, t0 + TimeDelta::hours(47)), 1);
        assert_eq!(days_since(t0, t0 + TimeDelta::days(30)), 30);
        assert_eq!(days_since(t0, t0 - TimeDelta::days(3)), 0);
    }

    /// Every event carries the install's age as of the event, not of launch.
    #[test]
    fn every_event_carries_days_since_install() {
        let tel = telemetry(Utc::now() - TimeDelta::days(7) - TimeDelta::hours(1));
        let body = build_body(&tel, "app_opened", json!({ "k": "v" }));
        assert_eq!(body["event"], "app_opened");
        assert_eq!(body["properties"]["distinct_id"], "person");
        assert_eq!(body["properties"]["days_since_install"], 7);
        assert_eq!(body["properties"]["k"], "v");
    }
}
