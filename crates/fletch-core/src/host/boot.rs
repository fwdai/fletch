//! Bringing the engine up.
//!
//! Everything the Tauri `setup` closure used to do that is *not* about a window
//! lives here: the database, the in-process setting mirrors the spawn path reads
//! without a DB handle, the supervisor, the workflow scheduler, the roadmap
//! loops, the startup sweeps and (on a unix host) the termination handler. The
//! desktop calls [`boot`] on a thread of its own (so its window stays live while
//! a large database is backed up and migrated) and then does its own UI work
//! with the handles [`Engine`] hands back; a headless host calls the same
//! function and has nothing to add.
//!
//! No `tauri::` anywhere below, by design — that is the whole point of the
//! module. What genuinely needs the desktop is passed in as a closure
//! ([`BootConfig::focus`], [`BootConfig::on_supervisor`],
//! [`BootConfig::recover_db`], [`BootConfig::signals`]) or done by the caller
//! after [`boot`] returns. Every closure is `Send`, so the whole [`BootConfig`]
//! can be moved onto that thread.
//!
//! The order of the steps is the order `setup` ran them in, down to the
//! interleaving that looks arbitrary: several of these mirrors are read by
//! threads that start inside a later step, so "roughly the same order" is not
//! the same thing.

use std::path::PathBuf;
use std::sync::Arc;

use tokio::sync::broadcast;

use crate::host::sink::{BroadcastSink, FanoutSink, Sink, EVENT_BUFFER};
use crate::host::{EngineCtx, Event};
use crate::roadmap::Db;
use crate::supervisor::Supervisor;
use crate::workflow::service::WorkflowService;
use crate::workspace::WorkspaceManager;
use crate::{
    bin_resolve, codegraph, database, git_dist, github, linear, publish_prefs, rpc, sandbox,
    secrets, workspace,
};

/// How the host recovers a failed `database::init`.
///
/// The desktop prompts (move the DB aside / reveal logs / quit) and loops until
/// it has a live handle or the user quits, which is why this returns a [`Db`]
/// rather than a `Result`. A host with nobody to ask passes `None` and gets
/// [`BootError::Database`].
pub type DbRecovery = Box<dyn Fn(crate::error::Error) -> Db + Send>;

/// Host work that has to happen inside the boot sequence rather than after it;
/// see [`BootConfig::on_supervisor`].
pub type SupervisorHook = Box<dyn FnOnce(&Arc<Supervisor>) + Send>;

/// Builds the host's local speech engine once the engine context exists; see
/// [`BootConfig::dictation`]. A closure because the dispatcher it returns reads
/// the ctx's DB handle, and the ctx is made inside [`boot`].
pub type DictationHook = Box<dyn FnOnce(Arc<EngineCtx>) -> Arc<dyn crate::remote::Dispatch> + Send>;

/// Where [`boot`] is, for a host that shows startup progress; see
/// [`BootConfig::on_progress`]. The database phases are the ones that can take
/// seconds to minutes on a large install.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum BootPhase {
    OpeningDatabase,
    BackingUpDatabase,
    MigratingDatabase,
    /// The one-time move of the transcript log into its own file; the only
    /// phase that reports progress.
    RelocatingTranscripts,
    /// The database is open; everything after it is quick.
    StartingEngine,
}

impl From<database::DbPhase> for BootPhase {
    fn from(phase: database::DbPhase) -> Self {
        match phase {
            database::DbPhase::BackingUp => Self::BackingUpDatabase,
            database::DbPhase::Migrating => Self::MigratingDatabase,
            database::DbPhase::Relocating { .. } => Self::RelocatingTranscripts,
        }
    }
}

/// A [`BootPhase`] plus how far along it is, in percent, where the phase can
/// say (the engine's default is `None`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BootStep {
    pub phase: BootPhase,
    pub progress: Option<u8>,
}

impl From<BootPhase> for BootStep {
    fn from(phase: BootPhase) -> Self {
        Self {
            phase,
            progress: None,
        }
    }
}

impl From<database::DbPhase> for BootStep {
    fn from(phase: database::DbPhase) -> Self {
        let progress = match phase {
            database::DbPhase::Relocating { done, total } => {
                Some((done * 100 / total.max(1)).min(100) as u8)
            }
            _ => None,
        };
        Self {
            phase: phase.into(),
            progress,
        }
    }
}

/// Called from the booting thread, once per phase in order, and again for
/// each progress update within a phase.
pub type BootProgress = Box<dyn Fn(BootStep) + Send + Sync>;

/// What a caught SIGINT/SIGTERM does once the children are dead; see
/// [`BootConfig::signals`].
#[cfg(unix)]
pub type ExitHook = Box<dyn FnOnce() + Send>;

/// Whether this engine owns the state roots it is about to use — the agent
/// checkouts root (`$FLETCH_WORKSPACES_ROOT`, default `~/.fletch/workspaces`),
/// the RPC mailbox root (`$FLETCH_RPC_ROOT`, default `~/.fletch/rpc`) and the
/// toolchain cache (`$FLETCH_TOOLCHAIN_CACHE_ROOT`, default
/// `~/.fletch/toolchain-cache`; see `sandbox::toolchain_cache`).
///
/// "Owns" means: this engine's database is the only authority over what lives
/// under those roots, so [`boot`]'s startup housekeeping may treat anything the
/// database doesn't account for as garbage. It is the host's answer and not
/// something the engine can infer from how the roots were configured: a
/// `fletch-host` derives its own roots and points the env vars at them (see
/// `fletch_host::serve`), and a root the engine configured itself is exactly a
/// root it must sweep.
pub enum StateRoots {
    /// This engine is the only writer under its roots. The desktop on its
    /// default `~/.fletch` and every `fletch-host` pass this.
    Owned,
    /// The roots were handed down by a *parent* Fletch: the nested-Fletch Run
    /// (dogfooding) points the child at sandbox-writable temp roots
    /// (`sandbox::nested_rpc_root`) and reclaims them itself
    /// (`sandbox::cleanup_nested_rpc_roots`). The child's database knows nothing
    /// about what else is under them, so it sweeps nothing.
    Inherited,
}

impl StateRoots {
    /// What the desktop passes. The desktop never sets the override env vars
    /// itself, so finding one set means a parent Fletch redirected this process
    /// — the one case where the roots are not ours to sweep.
    pub fn from_env() -> Self {
        Self::from_overrides(
            [
                crate::workspace::WORKSPACES_ROOT_ENV,
                rpc::RPC_ROOT_ENV,
                sandbox::TOOLCHAIN_CACHE_ROOT_ENV,
            ]
            .map(std::env::var_os),
        )
    }

    /// Pure core of [`Self::from_env`], so the desktop's rule is testable
    /// without mutating the process-global env vars.
    fn from_overrides(overrides: [Option<std::ffi::OsString>; 3]) -> Self {
        if overrides.iter().flatten().any(|v| !v.is_empty()) {
            Self::Inherited
        } else {
            Self::Owned
        }
    }

    /// Whether [`boot`] may sweep the orphans it finds under these roots.
    fn owned(&self) -> bool {
        matches!(self, Self::Owned)
    }
}

/// What the engine needs from its host to start.
pub struct BootConfig {
    /// Fletch's data directory. Must already exist.
    pub data_dir: PathBuf,
    /// Whether the checkout, RPC mailbox and toolchain cache roots this engine
    /// will use are this engine's to sweep. See [`StateRoots`].
    pub state_roots: StateRoots,
    /// Where the engine's events go — the desktop webview, or nothing at all.
    /// [`boot`] wraps it in a fanout with its own broadcast (see
    /// [`Engine::events`]), so the host's sink keeps receiving everything it
    /// did before.
    pub sink: Sink,
    /// Is the user looking at this host right now? See [`EngineCtx::focus`].
    pub focus: Box<dyn Fn() -> bool + Send + Sync>,
    /// The runtime the engine's background tasks belong to (`host::runtime`).
    pub runtime: tokio::runtime::Handle,
    pub remote: RemoteBoot,
    /// The host's local speech engine, for the five `dictation_*` ops. The
    /// desktop passes its whisper-backed dispatcher; a host without one passes
    /// `None`, and those ops answer "unavailable" (see
    /// [`crate::remote::SupervisorDispatch::with_dictation`]).
    pub dictation: Option<DictationHook>,
    /// Recovery for a failed `database::init`; `None` boots no further.
    pub recover_db: Option<DbRecovery>,
    /// Told which [`BootPhase`] is starting, for a host with something to show
    /// it on. `None` for a host with no screen.
    pub on_progress: Option<BootProgress>,
    /// Run once the supervisor exists and before anything resumes work. The
    /// desktop arms its activity monitor here rather than after [`boot`]: the
    /// monitor subscribes to the supervisor's status broadcast, and
    /// `resume_active_runs` (a few steps below) can bring an agent up, so
    /// arming afterwards would leave a window whose transitions nobody saw.
    pub on_supervisor: Option<SupervisorHook>,
    /// Install the SIGINT/SIGTERM handler, running this closure once the
    /// supervisor's children are dead so the host can exit its own way (the
    /// desktop flags the quit as confirmed and asks Tauri to exit). `None`
    /// installs no handler — what a test wants, since the handler is
    /// process-wide.
    #[cfg(unix)]
    pub signals: Option<ExitHook>,
}

/// Whether this host serves paired devices.
// `Off` is what a test and the "local engine off" desktop setting pass; the
// desktop always wants `Desktop`, and `fletch-host serve` always wants
// `Headless`.
#[allow(dead_code)]
pub enum RemoteBoot {
    /// No listener, no taps, no device store.
    Off,
    /// Today's desktop behaviour: install the taps unconditionally and start
    /// the listener if the stored setting says so.
    Desktop,
    /// A host with no window: the listener always starts, whatever
    /// `remote.enabled` says, because serving devices is the only reason the
    /// process exists. Each field overrides the stored setting *for this run
    /// only* — nothing here is written back (the settings pane's
    /// `remote_set_*` commands are what persist a user's choice). The one
    /// write the desktop's `boot` makes, Fletch's relay into an empty
    /// `remote.relay_url` while remote access is on, is not made here.
    Headless {
        /// `None` uses the stored `remote.port`, or [`crate::remote::DEFAULT_PORT`].
        port: Option<u16>,
        relay: HeadlessRelay,
        /// The name a paired device shows for this host. `None` asks the
        /// machine, as the desktop does.
        name: Option<String>,
    },
}

/// What a headless host does about the relay.
pub enum HeadlessRelay {
    /// Whatever `remote.relay_url` says, which is what the desktop does.
    Stored,
    /// Dial this one instead.
    Url(String),
    /// No outbound link this run, whatever is stored (`--no-relay`).
    Off,
}

/// The engine, booted. Everything a host has to hold on to: the desktop hands
/// most of these to `app.manage` for its commands to read.
pub struct Engine {
    pub ctx: Arc<EngineCtx>,
    pub db: Db,
    /// The supervisor's own workspace manager. The desktop reaches it through
    /// the supervisor, so nothing here reads it yet; the host CLI's project
    /// commands will.
    #[allow(dead_code)]
    pub workspace: Arc<WorkspaceManager>,
    pub supervisor: Arc<Supervisor>,
    pub workflows: Arc<WorkflowService>,
    /// `None` under [`RemoteBoot::Off`].
    pub remote: Option<Arc<crate::remote::RemoteState>>,
    /// Every engine event, for the host's own subscribers. The remote taps are
    /// already subscribed (see [`RemoteBoot::Desktop`]), which is why the
    /// desktop ignores this; a headless host can watch it without a webview.
    #[allow(dead_code)]
    pub events: broadcast::Sender<Event>,
}

/// Why the engine could not start. The database is fatal for every host; the
/// listener is only reachable under [`RemoteBoot::Headless`], where it is
/// fatal because a host that cannot be reached by any client has nothing left
/// to do. Every other step is best-effort and logs.
#[derive(Debug)]
pub enum BootError {
    Database(crate::error::Error),
    /// The listener could not bind (the port is taken, most likely).
    Remote(crate::error::Error),
}

impl std::fmt::Display for BootError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Database(e) => write!(f, "database init failed: {e}"),
            Self::Remote(e) => write!(f, "{e}"),
        }
    }
}

impl std::error::Error for BootError {}

/// Bring the engine up in this process.
pub fn boot(cfg: BootConfig) -> Result<Engine, BootError> {
    let BootConfig {
        data_dir,
        state_roots,
        sink: host_sink,
        focus,
        runtime,
        remote,
        dictation,
        recover_db,
        on_progress,
        on_supervisor,
        #[cfg(unix)]
        signals,
    } = cfg;
    let report = |step: BootStep| {
        if let Some(on_progress) = &on_progress {
            on_progress(step);
        }
    };

    let headless = matches!(remote, RemoteBoot::Headless { .. });
    // Before the first secret is read (the seeds a few steps below): a headless
    // process has no login keychain to unlock, so it keeps its secrets in the
    // settings table even where the desktop would not. See `secrets`.
    if headless {
        secrets::use_settings_store_only();
    }

    report(BootPhase::OpeningDatabase.into());
    let db = match database::init_with_progress(&data_dir, &|phase| report(phase.into())) {
        Ok(db) => db,
        Err(e) => match recover_db {
            Some(recover) => recover(e),
            None => return Err(BootError::Database(e)),
        },
    };
    report(BootPhase::StartingEngine.into());

    // The runtime the engine's background tasks belong to. Published before
    // anything below can spawn, so the engine never has to reach for `tauri::`
    // to start a task (see `host::runtime`). Watched from its own thread, so
    // a runtime whose every worker is pinned is in the log rather than silent
    // (see `host::watchdog`).
    crate::host::watchdog::start(&runtime);
    crate::host::runtime::init(runtime);

    // Where the engine's events go: the host's own sink (the desktop webview,
    // as always), plus a broadcast the host's subscribers read — today the
    // remote event taps, which used to be `listen_any` taps on the Tauri bus.
    // The fanout is kept concrete because the push-alert tap is added to it
    // further down, once the remote state it needs exists.
    let (events, _) = broadcast::channel(EVENT_BUFFER);
    let sink = Arc::new(FanoutSink::new(vec![
        host_sink.clone(),
        Arc::new(BroadcastSink(events.clone())),
    ]));

    // What the engine gets instead of an `AppHandle`: where its events go, the
    // DB handle it shares with the commands, and the "is the user looking at
    // this?" question only a host can answer. Built here so everything below is
    // constructed with it; the supervisor and the workflow service are published
    // onto it as they appear (they are what the engine used to fetch back out of
    // Tauri's managed state).
    let ctx = Arc::new(EngineCtx::new(sink.clone(), db.clone(), focus));

    // Seed the in-memory agent binary override registry so binary resolution
    // (deep in spawn/probe paths, with no DB handle) can honor user-set custom
    // paths without touching the DB each time.
    bin_resolve::set_agent_overrides(database::load_agent_bin_overrides(&db.lock()));

    // Publish this engine's data dir for the sandbox layer, before anything
    // below can spawn an agent. The macOS profile has to deny a confined agent
    // read *and* write on the directory holding this engine's database (the
    // GitHub token in plaintext on a host), its Noise host key and its device
    // store — and it cannot work that directory out for itself: `data_dir()` is
    // the desktop's bundle directory, while a `fletch-host` lives under
    // `~/Library/Application Support/fletch-host` or wherever `--data-dir`
    // points. So it comes from the boot config, the one place that knows.
    sandbox::set_data_dir(data_dir.clone());

    // The engine of a new agent is chosen automatically: a box when one can
    // boot, seatbelt otherwise on macOS, and always a box off macOS, where
    // there is no seatbelt (`boxes::engine_for_new_agent`). A host off macOS
    // that cannot boot one still comes up: it says why here. A new workspace
    // there gets a box at a connected cloud provider that can take it
    // (`sandbox::default_workspace_type`); with none, every spawn refuses
    // with the same reason.
    if !cfg!(target_os = "macos") {
        if let Some(problem) = sandbox::boxes::runtime_refusal() {
            tracing::warn!(
                problem,
                "no box can boot on this host, and off macOS the box is the only sandbox: \
                 a new workspace gets a machine at a connected cloud provider, and with none \
                 connected agents will not start"
            );
        }
    }

    {
        // Seed the publish-approval mirror the same way: the git dispatcher
        // reads it on the spawn path, where there is no DB handle.
        rpc::approval::set_enabled(rpc::approval::parse_enabled(
            database::get_setting(&db.lock(), rpc::approval::SETTING).as_deref(),
        ));
        rpc::approval::set_wait_secs(rpc::approval::parse_wait_secs(
            database::get_setting(&db.lock(), rpc::approval::WAIT_SETTING).as_deref(),
        ));
        // And the publish preferences the same dispatcher (and the PR path)
        // read: branch prefix and draft PRs.
        publish_prefs::set_branch_prefix(
            &database::get_setting(&db.lock(), publish_prefs::BRANCH_PREFIX_SETTING)
                .unwrap_or_default(),
        );
        publish_prefs::set_draft_prs(publish_prefs::parse_draft_prs(
            database::get_setting(&db.lock(), publish_prefs::DRAFT_PRS_SETTING).as_deref(),
        ));
        // The attribution switch, read by the agent arg builders and the spawn
        // path's instruction notes.
        crate::attribution::set_removed(crate::attribution::parse(
            database::get_setting(&db.lock(), crate::attribution::SETTING).as_deref(),
        ));
        // The alert opt-out, read off threads with no DB handle. (Dictation's
        // is the desktop's to seed — it belongs to a capture session, not to
        // the engine.)
        crate::remote::push::set_turn_complete(crate::remote::push::parse_turn_complete(
            database::get_setting(&db.lock(), crate::remote::push::TURN_COMPLETE_SETTING)
                .as_deref(),
        ));
        // The ship-loop alert opt-out (checks settled, review comment, PR
        // merged or closed), same mechanics.
        crate::remote::push::set_pr_activity(crate::remote::push::parse_pr_activity(
            database::get_setting(&db.lock(), crate::remote::push::PR_ACTIVITY_SETTING).as_deref(),
        ));
    }

    // Seed the in-memory code-indexing consent (mirror of the
    // `code_indexing_enabled` setting, default on) so the spawn path can read it
    // without a DB handle. If enabled, kick a silent background install of the
    // codegraph bundle — non-fatal: a failure just means MCP injection doesn't
    // happen until a later successful install (retried next launch or when the
    // user re-toggles).
    {
        let enabled = codegraph::parse_enabled(
            database::get_setting(&db.lock(), codegraph::SETTING).as_deref(),
        );
        codegraph::set_enabled(enabled);
        if enabled {
            crate::host::spawn(async {
                if let Err(e) = codegraph::ensure_installed().await {
                    tracing::warn!(error = %e, "codegraph startup install failed; continuing");
                }
            });
        }
    }

    // A box launch signs in with the host's login, so nothing reads the claude
    // setup token past versions stored. Delete it rather than leave a live
    // credential behind.
    delete_retired_secret(&db, "claude_container_token");

    // Unified git resolution: point the portable-install root at app data, wire
    // the fallback commit identity to the signed-in profile, and kick off
    // resolve-or-download in the background — at launch, not at the onboarding
    // readiness screen, so a git-less machine is usually ready before the user
    // gets there.
    git_dist::init(data_dir.join(git_dist::INSTALL_DIR_NAME));
    // Seed the in-process GitHub token so API calls and git network auth work
    // without a DB handle (updated on sign-in). A headless host may be handed
    // one out-of-band instead, to keep it out of the database entirely — then
    // that value is used for this process's lifetime and never written. A user
    // who connected with the GitHub CLI's login has no stored token: `gh` is
    // asked for it, off the boot path.
    let cli_login = github::cli::parse_preferred(
        database::get_setting(&db.lock(), github::cli::SOURCE_SETTING).as_deref(),
    );
    github::cli::set_preferred(cli_login);
    match headless
        .then(|| {
            supplied_github_token(
                std::env::var("FLETCH_GITHUB_TOKEN").ok(),
                std::env::var_os("CREDENTIALS_DIRECTORY").map(PathBuf::from),
            )
        })
        .flatten()
    {
        Some((token, source)) => github::client::seed_token_from(Some(token), source),
        None if cli_login => {
            crate::host::spawn(github::cli::sync());
        }
        None => seed_secret_mirror(&db, github::TOKEN_SETTING, github::seed_token),
    }
    // Same for the Linear API key, so the issue adapters — reached from poll
    // paths with no DB handle — see a key pasted in a previous run.
    seed_secret_mirror(&db, linear::TOKEN_SETTING, linear::seed_token);
    {
        let db = db.clone();
        git_dist::set_identity_source(Box::new(move || database::get_account_identity(&db.lock())));
    }
    {
        let sink = sink.clone();
        crate::host::spawn(git_dist::startup(move |payload| {
            crate::host::emit(sink.as_ref(), "git-dist:state", &payload);
        }));
    }

    // One-time move of the legacy on-disk checkouts root
    // (`~/.fletch/worktrees` → `~/.fletch/workspaces`) for installs that predate
    // the rename. Best-effort; runs before the supervisor provisions any checkout
    // so restores resolve to the new location.
    workspace::migrate_default_checkouts_root();

    let workspace = Arc::new(WorkspaceManager::new(db.clone()));

    // Drop RPC mailboxes left by agents that are gone. Teardown removes them
    // now, but installs predating that carry one leaked dir per agent ever
    // spawned. Runs before anything spawns, so every mailbox present is either a
    // live agent's or an orphan. Skipped only for a nested Fletch, whose roots
    // are the parent's (see `StateRoots`).
    if state_roots.owned() {
        match (workspace.live_agent_ids(), rpc::rpc_root()) {
            (Ok(live), Ok(root)) => rpc::sweep_orphan_mailboxes_in(&root, &live),
            (Err(e), _) | (_, Err(e)) => {
                tracing::warn!(error = %e, "skipping rpc mailbox sweep")
            }
        }
        // Finish any checkout an abandoned spawn set aside but could not
        // delete (`workspace::discard_root`); nothing else revisits those.
        match workspace::checkouts_root() {
            Ok(root) => workspace::sweep_discarded_checkouts(&root),
            Err(e) => tracing::warn!(error = %e, "skipping discarded-checkout sweep"),
        }
        // Toolchain caches of projects deleted while no engine ran (or that a
        // deletion's own reclaim failed to remove), and the pre-project
        // layout. Owned for the same reason.
        match (workspace.project_ids(), dirs::home_dir()) {
            (Ok(live), Some(home)) => sandbox::reclaim_toolchain_caches(&home, &live),
            (Err(e), _) => tracing::warn!(error = %e, "skipping toolchain cache reclaim"),
            (_, None) => tracing::warn!("skipping toolchain cache reclaim: no home directory"),
        }
    }

    // Relink checkouts still borrowing objects from where their repository
    // used to be. A relocate relinks its live checkouts itself; this catches
    // the ones relocated before it did, or whose relink failed. A cheap read
    // of one small file per checkout when nothing moved. Not a sweep: it
    // touches only checkouts the database names, so it runs under inherited
    // roots too.
    match workspace.live_checkouts() {
        Ok(checkouts) => {
            crate::host::spawn(sandbox::provision::relink_checkouts(checkouts));
        }
        Err(e) => tracing::warn!(error = %e, "skipping the checkout relink"),
    }

    // Projects with no icon decided — those from before icons — get the one
    // their repositories already have, once, in the background: a scan that
    // finds nothing records the initial, so the next boot skips the project.
    let (icons, icon_sink) = (workspace.clone(), ctx.sink.clone());
    crate::host::spawn(async move {
        let found = tokio::task::spawn_blocking(move || icons.detect_missing_icons()).await;
        if matches!(found, Ok(true)) {
            crate::supervisor::emit_workspace_changed(icon_sink.as_ref());
        }
    });

    let supervisor = Arc::new(Supervisor::new(workspace.clone()));
    ctx.set_supervisor(supervisor.clone());
    // Before any box boots: each one's forwarded ports reach its run state.
    supervisor.follow_forwarded_ports(ctx.clone());

    // Seeded before the hook can arm the monitor, so a stored opt-out never
    // takes the assertion (and holds it through the release debounce) when
    // remote control autostarts below.
    crate::power::ActivityMonitor::global()
        .set_keep_awake_on_power(crate::power::load_keep_awake_on_power(&db.lock()));

    // The host's own pre-resume work (the desktop's activity monitor). Before
    // the workflow service, for the reason `on_supervisor` documents.
    if let Some(hook) = on_supervisor {
        hook(&supervisor);
    }

    // Workflow engine: the run service + active-run registry. Its driver wraps
    // the supervisor; runs left `pending`/`running` by a prior session are
    // re-driven now.
    let wf_driver: Arc<dyn crate::workflow::driver::AgentDriver> = Arc::new(
        crate::workflow::driver::SupervisorDriver::new(supervisor.clone(), ctx.clone()),
    );
    let workflows = Arc::new(WorkflowService::new(db.clone(), wf_driver, ctx.clone()));
    ctx.set_workflows(workflows.clone());
    workflows.resume_active_runs();
    // The roadmap queue drainer: turns `queued` roadmap items into runs through
    // the service above, and settles finished runs back onto the board. Started
    // after `resume_active_runs` so a run this process is already re-driving is
    // counted against the per-project concurrency cap before the first tick can
    // dispatch anything.
    crate::roadmap::drainer::spawn(ctx.clone(), db.clone(), workflows.clone());
    // The other end of the same loop: watch the PRs of items already `in_review`
    // and ship them when they merge. Host-side on purpose — the webview's PR
    // polling stops with the window, and a queue whose dependants unblock only
    // while you are looking at the board is not an autonomous queue. Sweeps once
    // now (a PR may well have merged while the app was closed), then sleeps
    // until there is something to watch.
    crate::roadmap::merge_sweep::spawn(ctx.clone(), db.clone());
    // The inbox's triage: hands the PM a turn for freshly captured rows, the
    // way the drainer hands it a settle review. Sleeps until a capture.
    crate::roadmap::triage::spawn(ctx.clone(), db.clone());
    // The ship loop's eyes while the window is shut: read every agent's bound
    // open PR once a minute (state and CI, review threads every other tick),
    // and closed PRs every five minutes so a reopen is discovered. Emit a
    // `pr:*` event per change, so a paired phone hears about failed checks, a
    // reviewer's comment, a merge or a reopen without the Git panel polling.
    // Reads once now to seed its memory — the seed announces each open PR's
    // state and nothing else, so a restart does not re-raise last week's
    // threads.
    crate::supervisor::pr_watch::spawn(ctx.clone(), supervisor.clone());
    // Delegations (`delegate_git`) run to their end on the host: the held
    // trigger is delivered when the agent settles, and the outcome is decided
    // here once rather than by whichever windows happen to be open.
    crate::supervisor::delegation::spawn(ctx.clone(), supervisor.clone());
    // The local review loop: a hidden reviewer reads a coder's checkout on PR
    // open (or on request) and reports findings as review threads; the host
    // judges staleness and re-reviews, so it keeps going with every window
    // shut.
    crate::review::engine::spawn(ctx.clone(), supervisor.clone());
    // Autopilot nurses every enrolled open PR to mergeable — fix the checks,
    // update the branch, answer the review — through the delegations above.
    // On the host because it has to keep going with every window shut, and
    // act once however many clients are watching.
    crate::autopilot::spawn(ctx.clone(), supervisor.clone());
    // Archive sidebar workspaces left idle past the user's threshold — only
    // ones that are clean and fully pushed, so nothing unrecoverable goes.
    crate::supervisor::auto_archive::spawn(ctx.clone(), supervisor.clone(), db.clone());
    // Fetch every project's base on its source repo every five minutes, so a
    // checkout's base (`git::resolve_base`) is the one that moved on GitHub.
    // Once per host, window or no window — it used to be a webview timer.
    crate::supervisor::base_freshness::spawn(supervisor.clone());
    // Reload follow-ups that were queued behind an in-flight turn when a prior
    // run exited, so a mid-turn message survives a restart. They rest in the
    // queue and flush on the user's next send (no auto-spawn).
    supervisor.rehydrate_pending_messages();

    // Paired-device remote access. The event taps go in unconditionally (with
    // nothing connected, forwarding short-circuits before it touches a payload);
    // whether the listener starts is the one thing the two hosts disagree about.
    // On the desktop it starts only if the user turned it on, and a failure is
    // never fatal — the app is a desktop app first. Headless it always starts,
    // and a failure ends the boot, because a host nothing can reach has no
    // second purpose to fall back on.
    let remote = match remote {
        RemoteBoot::Off => None,
        // Both hosts build the same thing; only what they do with it differs.
        serving => {
            let mut dispatch =
                crate::remote::SupervisorDispatch::new(ctx.clone(), supervisor.clone());
            if let Some(build) = dictation {
                dispatch = dispatch.with_dictation(build(ctx.clone()));
            }
            let dispatch = Arc::new(dispatch);
            // `RemoteState::new` cannot fail: the state has to be managed even
            // when the device store or the host key is unusable, or
            // `remote_status` panics the moment Settings opens. Such a failure
            // travels as `RemoteStatus::error` instead.
            let state = crate::remote::RemoteState::new(&data_dir.join("remote"), dispatch);
            ctx.set_host_id(state.host_id());
            // Forwarding rides the broadcast; the push-alert tap has to run
            // inside each emit, so it comes back as a sink and joins the fanout
            // here (see `remote::push`).
            sink.add(crate::remote::install_taps(
                &ctx,
                state.clone(),
                events.subscribe(),
            ));
            let (enabled, port, relay_url) = {
                let conn = db.lock();
                (
                    crate::remote::parse_enabled(
                        database::get_setting(&conn, crate::remote::ENABLED_SETTING).as_deref(),
                    ),
                    crate::remote::parse_port(
                        database::get_setting(&conn, crate::remote::PORT_SETTING).as_deref(),
                    ),
                    database::get_setting(&conn, crate::remote::RELAY_URL_SETTING),
                )
            };
            match serving {
                RemoteBoot::Off => unreachable!("handled above"),
                RemoteBoot::Desktop => {
                    // Someone is at this screen, so a phone may pair by asking
                    // and being accepted here. The host's own sink, not the
                    // fanout: the prompt is for this window, never for the
                    // remote taps. A headless host installs none and refuses
                    // such requests, which sends the phone to the code.
                    state.prompts().set_confirmer(host_sink.clone());
                    // The desktop's relay is on whenever remote access is: with
                    // nothing stored, Fletch's own is written in and used.
                    let relay_url = if enabled {
                        Some(crate::remote::ensure_relay_setting(&db.lock()))
                    } else {
                        relay_url
                    };
                    // The URL is stored before the autostart, so `start` brings
                    // the host link up with the listener. Safe outside the async
                    // runtime: nothing is enabled yet, so this cannot spawn the
                    // link task here.
                    if let Err(e) = state.set_relay(relay_url) {
                        tracing::warn!(error = %e, "remote: stored relay url rejected");
                    }
                    if enabled {
                        // `start` binds synchronously but spawns onto the async
                        // runtime, so it has to run inside it.
                        let state = state.clone();
                        crate::host::spawn(async move {
                            if let Err(e) = state.start(port) {
                                tracing::error!(error = %e, "remote: autostart failed");
                            }
                        });
                    }
                }
                RemoteBoot::Headless {
                    port: port_override,
                    relay,
                    name,
                } => {
                    if let Some(name) = name.as_deref() {
                        crate::remote::set_name_override(name);
                    }
                    let relay_url = match relay {
                        HeadlessRelay::Stored => relay_url,
                        HeadlessRelay::Url(url) => Some(url),
                        HeadlessRelay::Off => None,
                    };
                    // A URL the CLI passed is a typo worth refusing outright,
                    // unlike a stored one the settings pane already validated.
                    if let Err(e) = state.set_relay(relay_url) {
                        return Err(BootError::Remote(e));
                    }
                    // Unconditional, and synchronous so a port clash is the
                    // process's exit status rather than a log line nobody reads:
                    // `serve` runs `boot` inside its runtime for this reason.
                    // The stored `remote.enabled` is not consulted and not
                    // written — a host serves devices by definition.
                    state
                        .start(port_override.unwrap_or(port))
                        .map_err(BootError::Remote)?;
                }
            }
            Some(state)
        }
    };

    // Reclaim nested-Fletch RPC mailbox and checkout roots left in the temp dir
    // by dead instances (dogfooding runs). Live instances' roots are pid-keyed
    // and skipped, so a side-by-side Fletch is left untouched.
    sandbox::cleanup_nested_rpc_roots();
    sandbox::cleanup_nested_checkouts_roots();
    // The box engine: its settings mirrored in-process (with the defaults a
    // headless host has of its own), its `box:*` events through the fanout,
    // every live box-stamped agent's root routed to its box, and the helpers
    // of dead instances swept — on a thread, so startup never waits on it.
    sandbox::boxes::settings::set_headless(headless);
    sandbox::boxes::settings::seed(&db.lock());
    sandbox::boxes::set_event_sink(sink.clone());
    // The record of what boxes reach: written from the proxies' event path,
    // which has no ctx, and trimmed to its window once per start.
    sandbox::boxes::egress_log::install(db.clone());
    sandbox::boxes::egress_log::prune(&db.lock());
    // Which boxes are machines at a cloud provider, and the connections to
    // those providers: asked by agent id from paths with no ctx (a boot, a
    // launch, the spawn watchdog), before any box is registered below.
    sandbox::boxes::cloud::install(db.clone());
    // Each project's `.fletch/settings.json`, read into its mirror before any
    // box boots or has its disk looked at, and watched from further down
    // (`project_file`).
    crate::project_file::seed(&db.lock());
    sandbox::boxes::startup(&workspace);
    // A move between sandboxes the last run didn't finish: each workspace's
    // stamp says which side is it, and the other is cleared. Waited for, so
    // nothing launches into a workspace before its checkouts are in place;
    // with no move left over it is one missing-directory read.
    sandbox::boxes::block_on(crate::supervisor::settle_interrupted_moves(
        workspace.clone(),
    ));
    // The macOS sandbox's seeds, once every workspace is on its side: what
    // the last run left of them, and the workspaces still wanted as one.
    sandbox::seatbelt_startup();
    // And the image, downloaded on its own so boxes become the engine
    // without anyone asking for them. The desktop waits for onboarding to
    // have been completed once (its welcome carries the data-sharing
    // disclosure; `Onboarding` starts the download itself at that point); a
    // headless host was set up on purpose. Off the boot thread: the runtime
    // probe runs processes.
    let onboarded =
        database::get_setting(&db.lock(), ONBOARDING_COMPLETE_SETTING).as_deref() == Some("true");
    if headless || onboarded {
        std::thread::spawn(sandbox::boxes::setup::autostart);
    }
    crate::project_file::watch(db.clone(), sink.clone());

    // Quitting the desktop normally goes through `RunEvent::ExitRequested`, but
    // a SIGINT (Ctrl-C under `tauri dev`) or SIGTERM (sent by the OS on
    // logout/restart/shutdown, and by an init system to a host service) bypasses
    // it. Catch both via an async listener — safe to do real work here, unlike a
    // raw signal handler — kill the children, then let the host exit cleanly.
    // SIGKILL/crash can't be caught; for those the kernel closes our PTY masters
    // on death, which SIGHUPs each agent's process group as a backstop.
    #[cfg(unix)]
    if let Some(exit) = signals {
        let supervisor = supervisor.clone();
        let remote = remote.clone();
        crate::host::spawn(async move {
            use tokio::signal::unix::{signal, SignalKind};
            let mut sigint = signal(SignalKind::interrupt()).expect("install SIGINT handler");
            let mut sigterm = signal(SignalKind::terminate()).expect("install SIGTERM handler");
            tokio::select! {
                _ = sigint.recv() => {}
                _ = sigterm.recv() => {}
            }
            tracing::info!("termination signal received; killing child processes");
            crate::sandbox::boxes::close();
            supervisor.shutdown();
            // Off the nearby list before the process goes.
            if let Some(remote) = &remote {
                remote.withdraw_announcement();
            }
            exit();
        });
    }

    // Agents rest at Idle on boot — no process is spawned. The supervisor brings
    // one up lazily on the user's next interaction (the frontend resumes on
    // send), so nothing auto-spawns here.
    Ok(Engine {
        ctx,
        db,
        workspace,
        supervisor,
        workflows,
        remote,
        events,
    })
}

/// The frontend-owned flag (camelCase) written when the user finishes the
/// first-run onboarding, the flow that carries the data-sharing disclosure.
/// Absent on a brand-new install. Read here and by the desktop's telemetry
/// init, never written by the engine.
pub const ONBOARDING_COMPLETE_SETTING: &str = "onboardingComplete";

/// Startup retry pacing for an unavailable secret store: start at 30s (the
/// realistic case — a login-item launch racing the keychain unlock — resolves
/// quickly) and back off to a slow probe that never gives up. An unavailable
/// store must stay distinct from "no token" for the app's whole lifetime, not
/// just a startup window: a saved login must never read as signed-out only
/// because the keychain stayed locked past some deadline.
const SECRET_RETRY_START: std::time::Duration = std::time::Duration::from_secs(30);
const SECRET_RETRY_CAP: std::time::Duration = std::time::Duration::from_secs(300);

/// Call `attempt` at that pace until it reports it is done.
async fn retry_secret_store(mut attempt: impl FnMut() -> bool) {
    let mut delay = SECRET_RETRY_START;
    loop {
        tokio::time::sleep(delay).await;
        if attempt() {
            return;
        }
        delay = (delay * 2).min(SECRET_RETRY_CAP);
    }
}

/// Delete a secret nothing reads any more. An unavailable store retries in the
/// background until the delete lands: trying once per launch could never land
/// for a login item that races the keychain unlock every time, and would leave
/// a live credential (and any plaintext row, which `secrets::delete` only
/// reaches past the keychain) behind.
fn delete_retired_secret(db: &Db, key: &'static str) {
    let db = db.clone();
    if let Some(retry) = delete_or_retry(key, move || secrets::delete(&db.lock(), key)) {
        crate::host::spawn(retry);
    }
}

/// Run `delete`, and hand back what finishes the job if it failed.
fn delete_or_retry(
    key: &str,
    mut delete: impl FnMut() -> crate::error::Result<()> + Send + 'static,
) -> Option<impl std::future::Future<Output = ()> + Send + 'static> {
    let e = delete().err()?;
    tracing::warn!(key, error = %e, "secret store unavailable at startup; retrying the delete");
    Some(retry_secret_store(move || delete().is_ok()))
}

/// Seed an in-process secret mirror from the store at startup. A definitive
/// answer (present or absent) applies immediately; an *unavailable* store
/// (`Err` — e.g. the keychain is locked) retries in the background until it gets
/// one. `apply` must be the mirror's `seed_*` variant (`github::seed_token`,
/// `linear::seed_token`), which no-ops once any explicit set has run — a connect/disconnect that lands while a retry is
/// pending must win over the (possibly stale) value that retry read.
fn seed_secret_mirror(db: &Db, key: &'static str, apply: fn(Option<String>)) {
    match secrets::get(&db.lock(), key) {
        Ok(value) => apply(value),
        Err(e) => {
            tracing::warn!(key, error = %e, "secret store unavailable at startup; retrying");
            let db = db.clone();
            crate::host::spawn(retry_secret_store(move || {
                match secrets::get(&db.lock(), key) {
                    // A definitive answer ends the retry either way; the seed
                    // fn itself refuses to apply over an explicit set that
                    // happened while we waited (the mirror's seal), so a late
                    // read can't clobber fresher state. Applying a late None is
                    // skipped outright — the mirror already defaults to empty.
                    Ok(Some(value)) => {
                        apply(Some(value));
                        true
                    }
                    Ok(None) => true,
                    Err(_) => false,
                }
            }));
        }
    }
}

/// The GitHub token an operator supplied out-of-band, if any: the
/// `FLETCH_GITHUB_TOKEN` environment variable, else a systemd credential named
/// `github_token` (which systemd exposes as a file under
/// `$CREDENTIALS_DIRECTORY`). Headless only — see [`boot`].
///
/// Takes both inputs as arguments rather than reading the process environment
/// itself, so it can be tested: the environment is shared by every test in the
/// binary, and these tests run in parallel with the ones that boot an engine.
fn supplied_github_token(
    env: Option<String>,
    credentials_dir: Option<PathBuf>,
) -> Option<(String, github::client::TokenSource)> {
    if let Some(token) = env.map(|t| t.trim().to_string()).filter(|t| !t.is_empty()) {
        return Some((token, github::client::TokenSource::Env));
    }
    // The credential's name is the settings key it stands in for, so a unit
    // says `LoadCredential=github_token:<file>` and nothing else has to match.
    let path = credentials_dir?.join(github::TOKEN_SETTING);
    let token = match std::fs::read_to_string(&path) {
        Ok(token) => token.trim().to_string(),
        Err(e) => {
            // Not fatal: fall through to the stored token rather than leaving a
            // host that was signed in before with no GitHub at all.
            tracing::warn!(path = %path.display(), error = %e, "could not read the github_token credential");
            return None;
        }
    };
    (!token.is_empty()).then_some((token, github::client::TokenSource::Credential))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The runtime this test boots onto. Deliberately a `static`, not
    /// `#[tokio::test]`'s: `boot` publishes its handle process-wide
    /// (`host::runtime::init`, a `OnceLock`), so every *other* test's
    /// `host::spawn` in this binary lands on it too. A runtime that died with
    /// this test would leave their tasks unpolled.
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();

    /// The headless shape of a boot: a data dir, a sink the test can read, no
    /// remote listener, no signal handler. What the engine is supposed to hand
    /// back is a context its own code can reach the supervisor and the workflow
    /// service through — the two things it used to fetch out of Tauri's managed
    /// state.
    #[test]
    fn boot_returns_an_engine_whose_ctx_carries_the_services() {
        let runtime = RUNTIME.get_or_init(|| tokio::runtime::Runtime::new().unwrap());
        runtime.block_on(async {
            let dir = tempfile::tempdir().unwrap();
            let sink = Arc::new(crate::host::sink::RecordingSink::new());
            let phases = Arc::new(parking_lot::Mutex::new(Vec::new()));
            let engine = boot(BootConfig {
                data_dir: dir.path().to_path_buf(),
                // Not `Owned`: this test's database is empty, so an owned boot
                // would sweep every mailbox under the *real* `~/.fletch` root
                // of whoever is running the tests. The sweep's own wiring is
                // covered below.
                state_roots: StateRoots::Inherited,
                sink: sink.clone(),
                focus: Box::new(|| false),
                runtime: tokio::runtime::Handle::current(),
                remote: RemoteBoot::Off,
                dictation: None,
                recover_db: None,
                on_progress: Some({
                    let phases = phases.clone();
                    Box::new(move |step| phases.lock().push(step.phase))
                }),
                on_supervisor: None,
                #[cfg(unix)]
                signals: None,
            })
            .expect("boot");

            // A fresh database has nothing to back up, so no backup phase.
            assert_eq!(
                *phases.lock(),
                [
                    BootPhase::OpeningDatabase,
                    BootPhase::MigratingDatabase,
                    BootPhase::StartingEngine
                ]
            );

            assert!(engine.ctx.supervisor().is_some());
            assert!(engine.ctx.workflows().is_some());
            // The same instances, not fresh ones: everything the engine spawned
            // during boot holds these.
            assert!(Arc::ptr_eq(
                &engine.ctx.supervisor().unwrap(),
                &engine.supervisor
            ));
            assert!(Arc::ptr_eq(
                &engine.ctx.workflows().unwrap(),
                &engine.workflows
            ));
            assert!(
                engine.remote.is_none(),
                "RemoteBoot::Off started a listener"
            );

            // The host's sink is still in the path after boot wrapped it in the
            // fanout that feeds `Engine::events`. Not an equality assertion:
            // boot's own tasks (git resolution) emit through the same sink.
            let mut rx = engine.events.subscribe();
            crate::host::emit(engine.ctx.sink.as_ref(), "wf:run-deleted", "run-1");
            assert!(sink
                .events()
                .contains(&("wf:run-deleted".to_string(), serde_json::json!("run-1"))));
            let forwarded = tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                    let (name, _) = rx.recv().await.unwrap();
                    if name.as_ref() == "wf:run-deleted" {
                        return;
                    }
                }
            })
            .await;
            assert!(
                forwarded.is_ok(),
                "the event never reached the boot broadcast"
            );
        });
    }

    /// The desktop moves its whole config onto the boot thread.
    /// The store can stay locked for hours, so the retry backs off to its cap
    /// and keeps going rather than giving up: a retired credential has to go
    /// eventually, and a saved login must not read as signed out.
    #[tokio::test(start_paused = true)]
    async fn a_secret_store_retry_backs_off_to_its_cap_and_never_gives_up() {
        let start = tokio::time::Instant::now();
        let mut waits = Vec::new();
        let mut last = start;
        retry_secret_store(|| {
            let now = tokio::time::Instant::now();
            waits.push((now - last).as_secs());
            last = now;
            waits.len() == 7
        })
        .await;
        assert_eq!(waits, [30, 60, 120, 240, 300, 300, 300]);
    }

    /// A delete that lands first time leaves nothing to do.
    #[test]
    fn a_delete_that_lands_needs_no_retry() {
        assert!(delete_or_retry("k", || Ok(())).is_none());
    }

    /// A locked keychain fails the delete at launch: it keeps being tried until
    /// it lands, and stops there.
    #[tokio::test(start_paused = true)]
    async fn a_failed_delete_is_retried_until_it_lands() {
        let attempts = Arc::new(std::sync::atomic::AtomicUsize::new(0));
        let counted = attempts.clone();
        let retry = delete_or_retry("k", move || {
            let attempt = counted.fetch_add(1, std::sync::atomic::Ordering::SeqCst) + 1;
            if attempt < 4 {
                Err(crate::error::Error::Other("keychain locked".into()))
            } else {
                Ok(())
            }
        })
        .expect("the first attempt failed");
        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 1);

        retry.await;

        assert_eq!(attempts.load(std::sync::atomic::Ordering::SeqCst), 4);
    }

    /// A secret nothing reads goes at boot, its plaintext row with it.
    #[test]
    fn a_retired_secret_is_deleted() {
        let db = crate::workspace::tests::test_db();
        crate::secrets::set(&db.lock(), "retired-secret-test", "sk-ant-oat-old").unwrap();

        delete_retired_secret(&db, "retired-secret-test");

        assert_eq!(
            crate::secrets::get(&db.lock(), "retired-secret-test").unwrap(),
            None
        );
    }

    #[test]
    fn a_boot_config_can_cross_threads() {
        fn assert_send<T: Send>() {}
        assert_send::<BootConfig>();
    }

    /// A headless host can be handed its GitHub token instead of storing one.
    /// The environment wins over a credential; blank is not a token; a
    /// credential directory without the file falls back to the stored token.
    #[test]
    fn a_supplied_github_token_comes_from_the_env_then_a_credential() {
        use github::client::TokenSource;
        let dir = tempfile::tempdir().unwrap();
        let creds = dir.path().to_path_buf();
        std::fs::write(creds.join(github::TOKEN_SETTING), "  ghp_from_file\n").unwrap();

        assert_eq!(
            supplied_github_token(Some("ghp_from_env".into()), Some(creds.clone())),
            Some(("ghp_from_env".to_string(), TokenSource::Env))
        );
        // Blank (an `Environment=FLETCH_GITHUB_TOKEN=` nobody filled in) is not
        // a token, so the credential is still reached — and arrives trimmed,
        // since the file almost certainly ends in a newline.
        assert_eq!(
            supplied_github_token(Some("   ".into()), Some(creds.clone())),
            Some(("ghp_from_file".to_string(), TokenSource::Credential))
        );
        assert_eq!(
            supplied_github_token(None, Some(creds)),
            Some(("ghp_from_file".to_string(), TokenSource::Credential))
        );
        // Nothing supplied, and a credentials dir that holds other credentials
        // but not this one: boot falls back to the store.
        let empty = tempfile::tempdir().unwrap();
        assert_eq!(
            supplied_github_token(None, Some(empty.path().to_path_buf())),
            None
        );
        assert_eq!(supplied_github_token(None, None), None);
    }

    /// The desktop's rule: its own `~/.fletch` roots are its to sweep, and a
    /// redirect it did not ask for (the nested-Fletch Run's temp roots) is not.
    #[test]
    fn only_a_redirected_desktop_disowns_its_roots() {
        let temp = |s: &str| Some(std::ffi::OsString::from(s));
        assert!(StateRoots::from_overrides([None, None, None]).owned());
        assert!(StateRoots::from_overrides([temp(""), None, None]).owned());
        assert!(
            !StateRoots::from_overrides([temp("/tmp/fletch-worktrees/9/x"), None, None]).owned()
        );
        assert!(!StateRoots::from_overrides([None, temp("/tmp/fletch-rpc/9/x"), None]).owned());
        assert!(!StateRoots::from_overrides([None, None, temp("/cache/p1/nested")]).owned());
    }

    /// A host that configured its own RPC root still has to sweep it. The sweep
    /// used to skip any root set through `$FLETCH_RPC_ROOT`, which is exactly
    /// how `fletch-host` points the engine at its own — leaving every orphan
    /// mailbox there for good.
    #[test]
    fn an_owned_override_root_is_swept_at_boot() {
        let td = tempfile::tempdir().unwrap();
        // The shape `fletch-host` produces: a root of its own, nothing to do
        // with `~/.fletch`.
        let root = td.path().join("fletch-host").join("rpc");
        let orphan = root.join("orkney");
        rpc::ensure_mailbox(&orphan).unwrap();
        std::fs::write(
            orphan.join("requests").join("req-1.json"),
            r#"{"op":"git_publish"}"#,
        )
        .unwrap();
        let live = std::collections::HashSet::from(["fuji".to_string()]);
        let alive = root.join("fuji");
        rpc::ensure_mailbox(&alive).unwrap();

        // What `boot` does with an owned root, whatever configured it.
        assert!(StateRoots::Owned.owned());
        rpc::sweep_orphan_mailboxes_in(&root, &live);

        assert!(
            !orphan.exists(),
            "a pending request survived in an orphan mailbox under an owned override root"
        );
        assert!(alive.is_dir(), "a live agent's mailbox was swept");
    }
}
