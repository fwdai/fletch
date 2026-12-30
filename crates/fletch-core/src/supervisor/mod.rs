//! Coordinator between Tauri IPC commands and the running agents.

mod account_switch;
pub mod auto_archive;
pub mod base_freshness;
mod checkout_pr;
mod checkpoints;
pub mod delegation;
mod disposition;
mod events;
mod fork;
mod lifecycle;
mod live_turn;
mod login_refresh;
mod materialize;
mod messaging;
mod pr_set;
pub mod pr_watch;
mod rewind;
mod rpc_watch;
pub(crate) mod run;
mod sandbox_move;
mod session_switch;
mod session_sync;
mod shell;
mod turn_error;

pub use checkpoints::{PinnedCheckout, PinnedCode, RepoCheckpoint, RepoRestore, RestoreReport};
pub use disposition::ArchiveTrigger;
pub use events::emit_workspace_changed;
pub(crate) use events::{emit_pr_threads, emit_verification};
pub use fork::{ForkCode, ForkContext};
pub use lifecycle::{SpawnHandoff, SpawnRequest};
pub use live_turn::LiveTurnSnapshot;
pub use pr_set::sync_pr_set_links;
pub use rewind::{RewindOutcome, RewindScope};
pub use run::ProjectRunConfig;
pub use sandbox_move::{settle_interrupted_moves, CheckoutHold};
pub use session_sync::{
    bind_pr_snapshot, pr_map_key, resolve_all_pr_status, resolve_pr_state, AgentPrStatus,
    Discovery, PrSetEntry,
};

use parking_lot::Mutex;
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;
use tokio::sync::broadcast;

use crate::activity::Activity;
use crate::agent::Agent;
use crate::error::{Error, Result};
use crate::host::EngineCtx;
use crate::message_queue::MessageQueue;
use crate::run_session::RunSession;
use crate::workspace::{
    AgentRecord, AgentStatus, ClosedTurn, ProjectDeleteResult, TurnOutcome, Workspace,
    WorkspaceManager,
};

use events::emit_status;
use messaging::{drain_message_queue, drain_pending_respawn};

/// A runtime status transition, broadcast to in-process subscribers the moment
/// it is recorded. The workflow scheduler (`workflow::driver`) subscribes to
/// this channel so it can catch an arbitrarily fast `Running → Idle` flap
/// without polling: the Tauri `agent:status` event is the renderer's copy of
/// the same signal, but a broadcast receiver lets Rust code await transitions
/// deterministically. Distinct from the DB-persisted disposition — this is the
/// live in-memory value at the instant it changed.
#[derive(Debug, Clone)]
pub struct StatusEvent {
    pub agent_id: String,
    pub status: AgentStatus,
}

pub struct Supervisor {
    pub workspace: Arc<WorkspaceManager>,
    /// Live agent handles, keyed by agent id. INVARIANT: never hold this guard
    /// across any call into an `Agent` that touches its child — stdin/PTY
    /// writes, `interrupt`, `resize`, `shutdown`/`kill`. Those can block on a
    /// child that stopped draining its pipe, and this is one global lock, so
    /// blocking under it stalls every agent's I/O app-wide. Clone the `Arc` out
    /// via `live_agent` (or bind the value out of a `remove`) and drop the lock
    /// *first*; the sessions carry their own per-agent I/O mutexes, so the map
    /// lock only needs to protect membership. The `Arc` lets a clone outlive the
    /// guard so the actual I/O runs unlocked.
    pub agents: Mutex<HashMap<String, Arc<Agent>>>,
    pub generations: Mutex<HashMap<String, u64>>,
    pub activities: Mutex<HashMap<String, Box<dyn Activity>>>,
    /// When the turn the provider opened on its own began, per agent running
    /// one. Fletch delivered nothing to open it, so no turn row carries its
    /// clock; `persist_and_emit_status` closes it onto the turn it followed.
    /// Lost across a host restart, which costs that one run's time at most.
    pub(super) provider_runs: Mutex<HashMap<String, i64>>,
    /// When the turn each agent owes its user began, epoch millis: the turn as
    /// the user knows it, from the instant a message is accepted for an agent
    /// at rest until the agent is back at rest, across whatever stands between
    /// the two (a resting session's relaunch, the checkpoint, the hand-off).
    /// The one fact a client reads "working" and its clock from: every status
    /// carries it (`agent:status`, the records of a snapshot), and it is the
    /// start the turn's row is stamped with, so the time a turn is recorded to
    /// have run is the time its user waited. See [`Supervisor::open_turn`].
    pub(super) open_turns: Mutex<HashMap<String, i64>>,
    /// In-memory source of truth for live runtime status
    /// (Spawning/Running/Idle). The DB only persists durable
    /// dispositions, so a resting record loaded from it derives `Idle`;
    /// this map carries the real current status while an agent is live.
    pub statuses: Mutex<HashMap<String, AgentStatus>>,
    /// Per-agent workspace terminals, each open or still opening (see
    /// `shell::ShellSlot`).
    pub shells: Mutex<HashMap<String, shell::ShellSlot>>,
    /// Per-agent run-panel processes (dev server + setup). Reused
    /// across start/stop cycles so the log buffer survives.
    pub runs: Mutex<HashMap<String, Arc<RunSession>>>,
    /// Serializes agent creation/resume/restore against project
    /// deletion. A status snapshot alone cannot close the startup race.
    pub(super) agent_lifecycle: tokio::sync::Mutex<()>,
    /// Project ids currently being deleted. Fresh turns check and transition
    /// to Running while holding this lock, closing the idle-to-running race.
    pub(super) deleting_projects: Mutex<HashSet<String>>,
    /// Archive reservations and open input routes, per agent — the per-agent
    /// counterpart of `deleting_projects`. See `disposition::Disposal`.
    pub(super) disposal: Mutex<disposition::Disposal>,
    /// Agents whose workspace is moving between sandboxes right now: their
    /// checkouts are not at rest (`Supervisor::checkouts_at_rest`).
    pub(super) moving: Mutex<HashSet<String>>,
    /// Per agent, what a one-shot action in its checkouts holds shared for
    /// its duration (`Supervisor::hold_checkouts`) and a move holds
    /// exclusively, so it never snapshots a checkout an action is changing.
    pub(super) checkout_locks: Mutex<HashMap<String, Arc<tokio::sync::RwLock<()>>>>,
    /// One delivery at a time per agent. Each top-level entry point that can
    /// start a turn — `send_user_message`, and the queue flushes at turn end,
    /// after a spawn, a revive or a respawn — holds its agent's lock from the
    /// routing decision until the turn has started (`Supervisor::lock_delivery`).
    /// A delivery checkpoints before its turn starts; without this a message
    /// routed in that window could start its turn first. A send that waits
    /// here routes against the state the one before it left: as its follow-up.
    ///
    /// Never taken by `deliver_as_turn` or `flush_queued`, which run under it,
    /// and never held across a spawn (whose completion drains under it).
    /// Created on first use; dropped with the runtime (`detach_runtime`).
    pub(super) delivery_locks: Mutex<HashMap<String, Arc<tokio::sync::Mutex<()>>>>,
    /// Agent ids whose binary-path change couldn't be applied immediately
    /// because the agent was mid-turn. Drained at the next turn-end Idle
    /// transition (see `transition_active`), which respawns them onto the
    /// new binary. Empty in the common case.
    pub respawn_pending: Mutex<HashSet<String>>,
    /// Follow-up messages sent while a turn is in progress, awaiting delivery
    /// at the next turn boundary (per-turn agents, or claude paused on a tool
    /// gate). In-memory only — see `message_queue`.
    pub message_queue: Mutex<MessageQueue>,
    /// Agent ids whose workspace could not fetch its base branch from `origin`
    /// at provision time, so it started from the ref inherited from the source
    /// clone — possibly far behind the branch on the remote. Read at launch to
    /// fold a heads-up into the agent's brief (see
    /// `instructions::stale_base_note`) so it can tell the user, rather than
    /// silently doing work against a stale base. In-memory and advisory: an app
    /// restart clears it, which is fine — the warning is only useful while the
    /// workspace is new.
    pub stale_base: Mutex<HashSet<String>>,
    /// Agent ids whose current turn was stopped by the user. The dying process
    /// still converges on the Idle transition, so this flag lets the turn-end
    /// flush distinguish a natural completion (flush queued follow-ups) from a
    /// stop (keep them queued, don't auto-send — see `drain_message_queue`).
    pub interrupted: Mutex<HashSet<String>>,
    /// Last-emitted transcript-ingest health per agent, so `session:sync-health`
    /// fires on *change* only (real drift would otherwise spam an event every
    /// turn). Absent = healthy/never-degraded. In-memory only, event-driven —
    /// never persisted (see `session_sync`). Behind an `Arc` so the fire-and-
    /// forget sync task can hold it without borrowing `self`.
    pub sync_health: Arc<Mutex<HashMap<String, session_sync::SyncHealth>>>,
    /// Agent ids with a turn-end verification currently running, so a fresh turn
    /// end never launches a second concurrent verify for the same agent (they'd
    /// race on the checkout). Cleared when the background task finishes. Behind
    /// an `Arc` so the fire-and-forget task can drop its entry without borrowing
    /// `self`. See `trigger_turn_end_verification` in `session_sync`.
    pub verify_inflight: Arc<Mutex<HashSet<String>>>,
    /// The current turn's `agent:event` stream per agent, for a client that
    /// missed it (see `live_turn`). Cleared at the next turn start; removed on
    /// teardown. In-memory only.
    pub live_turns: Mutex<HashMap<String, live_turn::LiveTurn>>,
    /// Claude logins that drew a 401, and the one retry each gets (see
    /// `login_refresh`). In-memory only.
    logins: Mutex<login_refresh::Logins>,
    /// Stand-ins for the processes of the agents named, so a test can take a
    /// launch all the way through (`Supervisor::start_process`): each call
    /// makes the process one launch of the agent gets.
    #[cfg(test)]
    pub(super) scripted: Mutex<HashMap<String, ScriptedProcess>>,
    /// Fan-out of every runtime status transition (see [`StatusEvent`]). Held
    /// as the sender; subscribers call [`Supervisor::subscribe_status`]. The
    /// supervisor never reads it, so a dropped-receiver `send` error is ignored.
    status_tx: broadcast::Sender<StatusEvent>,
}

/// One attempt to bring an agent's process up, from the `Spawning` it begins
/// with ([`Supervisor::begin_launch`]) to its one outcome
/// ([`Supervisor::settle_launch`]): the process up, a failure, the spawn
/// timeout. Its identity is the generation it began under, which the process
/// it starts keeps.
///
/// Everything a launch does to its agent goes through this value, so a launch
/// can be ended from outside by retiring its generation and setting the
/// status that should stand (a stop of its machine rests the agent, a
/// teardown removes it, a newer attempt takes over). The ended attempt then
/// finds itself superseded wherever it is, keeps no process, and reports
/// nothing: its late failure cannot mark the agent failed, and its timeout
/// cannot fire on an attempt that came after it.
#[cfg(test)]
pub(super) type ScriptedProcess = Arc<dyn Fn() -> Agent + Send + Sync>;

#[derive(Debug, Clone)]
pub(super) struct Launch {
    agent_id: String,
    gen: u64,
}

impl Launch {
    pub(super) fn agent_id(&self) -> &str {
        &self.agent_id
    }
}

impl Supervisor {
    pub fn new(workspace: Arc<WorkspaceManager>) -> Self {
        Self {
            workspace,
            agents: Mutex::new(HashMap::new()),
            generations: Mutex::new(HashMap::new()),
            activities: Mutex::new(HashMap::new()),
            provider_runs: Mutex::new(HashMap::new()),
            open_turns: Mutex::new(HashMap::new()),
            statuses: Mutex::new(HashMap::new()),
            shells: Mutex::new(HashMap::new()),
            runs: Mutex::new(HashMap::new()),
            agent_lifecycle: tokio::sync::Mutex::new(()),
            deleting_projects: Mutex::new(HashSet::new()),
            disposal: Mutex::new(disposition::Disposal::default()),
            moving: Mutex::new(HashSet::new()),
            checkout_locks: Mutex::new(HashMap::new()),
            delivery_locks: Mutex::new(HashMap::new()),
            respawn_pending: Mutex::new(HashSet::new()),
            message_queue: Mutex::new(MessageQueue::new()),
            stale_base: Mutex::new(HashSet::new()),
            interrupted: Mutex::new(HashSet::new()),
            sync_health: Arc::new(Mutex::new(HashMap::new())),
            verify_inflight: Arc::new(Mutex::new(HashSet::new())),
            live_turns: Mutex::new(HashMap::new()),
            logins: Mutex::new(login_refresh::Logins::default()),
            #[cfg(test)]
            scripted: Mutex::new(HashMap::new()),
            // Capacity is generous: a lagging subscriber gets `Lagged` and
            // re-reads `status_of`, so overflow degrades to a resync, never a
            // lost terminal state. 1024 covers bursts across many live agents.
            status_tx: broadcast::channel(1024).0,
        }
    }

    /// Subscribe to runtime status transitions across all agents. To avoid a
    /// race the caller MUST subscribe *first*, then read [`Supervisor::status_of`],
    /// then loop on `recv()` — the subscribe-before-read discipline is what makes
    /// a fast `Running → Idle` flap unlosable (see `workflow::runner`).
    pub fn subscribe_status(&self) -> broadcast::Receiver<StatusEvent> {
        self.status_tx.subscribe()
    }

    /// The authoritative current status of an agent: the live in-memory value
    /// while it is tracked, else the DB-derived resting status on its record,
    /// else `None` once the agent no longer exists.
    pub fn status_of(&self, agent_id: &str) -> Option<AgentStatus> {
        self.live_status(agent_id)
            .or_else(|| self.workspace.agent(agent_id).ok().map(|r| r.status))
    }

    /// Ingest timestamp (ms) of this agent's most recent session record — how
    /// recently it did anything (auto-archive reads it). `None` before the first
    /// record lands.
    pub fn last_activity(&self, agent_id: &str) -> Option<i64> {
        self.workspace.last_activity(agent_id)
    }

    /// The events of this agent's current (or, once idle, most recent) turn,
    /// for a client rebuilding a log it missed the stream of. Empty for an
    /// agent with no buffered turn — one that never ran under this host
    /// process.
    pub fn read_live_turn(&self, agent_id: &str) -> LiveTurnSnapshot {
        self.live_turns
            .lock()
            .get(agent_id)
            .map(|t| t.snapshot())
            .unwrap_or_default()
    }

    /// Invalidate this agent's current spawn generation. Any gen-guarded
    /// background task (turn watchdog, RPC watcher) and any late process-exit
    /// handler captured the old number, so after this bump they see
    /// `current_gen != gen` and exit / no-op cleanly.
    ///
    /// A launch takes a generation of its own where it begins
    /// (`begin_launch`), and retires it when it ends without a process
    /// (`settle_launch`); teardown paths that don't launch (archive, discard,
    /// a stop of the agent's machine) must call this, or their loops spin for
    /// the app's lifetime and a late clean exit re-emits `Idle` for an
    /// already-gone agent (ghost entry). Returns the new generation.
    fn bump_generation(&self, agent_id: &str) -> u64 {
        let mut g = self.generations.lock();
        let gen = g.entry(agent_id.to_string()).or_insert(0);
        *gen += 1;
        *gen
    }

    /// `agent_id`'s current generation.
    fn generation(&self, agent_id: &str) -> u64 {
        self.generations.lock().get(agent_id).copied().unwrap_or(0)
    }

    /// Clone the live agent's handle under a short-lived `agents` lock.
    /// The only thing callers may do under the `agents` lock is this clone —
    /// all child I/O (stdin writes, PTY writes, interrupt, shutdown) must
    /// happen on the returned handle with the lock released (see the `agents`
    /// field doc). Returns `AgentNotFound` when the agent isn't live.
    pub(super) fn live_agent(&self, agent_id: &str) -> Result<Arc<Agent>> {
        self.agents
            .lock()
            .get(agent_id)
            .cloned()
            .ok_or_else(|| Error::AgentNotFound(agent_id.to_string()))
    }

    /// Kill and reap every live child process the supervisor is tracking:
    /// agent sessions (claude/codex/sandbox-exec), interactive shells, and
    /// run-panel dev servers (which hold ports). Called from the app's
    /// `ExitRequested` handler on quit.
    ///
    /// We can't rely on the per-session `Drop` impls firing here: the
    /// supervisor lives in tauri-managed state, which isn't reliably dropped
    /// when the macOS app terminates, so without this the children outlive
    /// the app. We take each map by value (releasing the lock immediately)
    /// and let the owned sessions drop, which runs their kill+reap and, for
    /// PTYs, closes the master fd (SIGHUP to the foreground group).
    pub fn shutdown(&self) {
        // Dev servers first — stopping them releases the ports they hold.
        let runs = std::mem::take(&mut *self.runs.lock());
        for run in runs.values() {
            run.stop();
        }
        drop(runs);

        // Interactive shells: PtySession::drop kills the child, and an open
        // still under way finds its slot gone and drops what it starts. Bound
        // first, so the drop runs after the guard is released (a temporary
        // guard in the `drop(...)` statement itself lives until its end).
        let shells = std::mem::take(&mut *self.shells.lock());
        drop(shells);

        // Agent sessions: `Agent::shutdown` consumes and drops, killing the
        // managed/pty/per-turn child. Bump each generation *first* so the
        // kill-induced process exit is recognized as our own intentional
        // teardown and ignored by `apply_exit_if_current` (stale gen), rather
        // than recorded as a crash — the same guard the timeout/resume teardown
        // paths use. Without it a launcher killed by the engine's teardown
        // exits non-zero, which persists a `last_error` and makes the agent
        // derive to `Error` on the next launch, forcing a manual Resume.
        // Bumping here makes every engine resume silently.
        let agents = std::mem::take(&mut *self.agents.lock());
        for (id, agent) in agents {
            self.bump_generation(&id);
            let _ = agent.shutdown();
        }

        // Box VMs last, once their ssh sessions are gone: a clean stop through
        // the guest, so no box disk is left dirty by the app quitting.
        crate::sandbox::shutdown_all();
    }

    /// Record + broadcast a runtime status transition. The in-memory map is
    /// the source of truth for live status (Spawning/Running/Idle); the DB
    /// only persists durable dispositions (last_error via update_agent_status).
    fn set_status(
        &self,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        status: AgentStatus,
        last_error: Option<String>,
    ) {
        let prev = self
            .statuses
            .lock()
            .insert(agent_id.to_string(), status.clone());
        tracing::debug!(
            agent_id = %agent_id,
            from = ?prev,
            to = ?status,
            "agent status transition"
        );
        self.follow_turn(ctx, agent_id, prev.as_ref(), &status);
        self.persist_and_emit_status(ctx, agent_id, status, last_error);
    }

    /// Open the turn `agent_id` owes its user, unless one is open already, and
    /// answer when it began. Called where a message is accepted for an agent
    /// at rest and where a held one starts on its way (`send_user_message`,
    /// `flush_queued`), so the turn covers the wait for the process as well as
    /// its run; a turn nothing announced (the provider's own, a native one)
    /// opens when its status goes Running (`follow_turn`). A turn opened here
    /// is announced as `turn:started`.
    pub(super) fn open_turn(&self, ctx: &Arc<EngineCtx>, agent_id: &str) -> i64 {
        let now = chrono::Utc::now().timestamp_millis();
        let (since, opened) = match self.open_turns.lock().entry(agent_id.to_string()) {
            std::collections::hash_map::Entry::Occupied(turn) => (*turn.get(), false),
            std::collections::hash_map::Entry::Vacant(turn) => (*turn.insert(now), true),
        };
        if opened {
            events::emit_turn_started(ctx.sink.as_ref(), agent_id, since);
        }
        since
    }

    /// When the turn `agent_id` owes its user began, while one is open.
    pub(super) fn turn_since(&self, agent_id: &str) -> Option<i64> {
        self.open_turns.lock().get(agent_id).copied()
    }

    /// Keep the open turn in step with a status change, ahead of the status
    /// being announced, which carries it. Running has a turn open. Coming to
    /// rest from Running ends it, as does going down (Stopped, Error). The
    /// rest of a process just launched (Idle from Spawning) ends nothing: a
    /// message held for it is still owed its turn, and a turn that has none
    /// coming is closed by whoever finds that out (`settle_turn`).
    fn follow_turn(
        &self,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        prev: Option<&AgentStatus>,
        next: &AgentStatus,
    ) {
        match next {
            AgentStatus::Running => {
                self.open_turn(ctx, agent_id);
            }
            AgentStatus::Idle if matches!(prev, Some(AgentStatus::Running)) => {
                self.open_turns.lock().remove(agent_id);
            }
            AgentStatus::Stopped | AgentStatus::Error => {
                self.open_turns.lock().remove(agent_id);
            }
            AgentStatus::Idle | AgentStatus::Spawning => {}
        }
    }

    /// Close a turn that was opened for a message no delivery is coming for,
    /// and say so: the agent is at rest (a busy one's turn ends with its
    /// status), so its status is announced again without the turn. Called by
    /// every entry point that tried to deliver, once it knows how that went,
    /// and by a stop. A no-op when there is nothing to close.
    pub(super) fn settle_turn(&self, ctx: &Arc<EngineCtx>, agent_id: &str) {
        if self.is_busy(agent_id) || self.open_turns.lock().remove(agent_id).is_none() {
            return;
        }
        let status = self.status_of(agent_id).unwrap_or(AgentStatus::Idle);
        emit_status(ctx.sink.as_ref(), agent_id, status, None, None);
    }

    /// Undo the Running a turn start raised, for a turn whose hand-off to the
    /// process failed before a byte was written (`deliver_as_turn`). Back to
    /// `resting` — the live status from before the start, `None` for an agent
    /// with no runtime entry — and announced to clients as idle, with none of
    /// the turn-end side effects: no queue drain, no sync, no closed-turn
    /// stats, because nothing ran. The turn row's start stamp goes too, so the
    /// retry can stamp its own and no unrelated Idle closes a turn that never
    /// ran. The caller re-queues the message for the next boundary. A status
    /// that moved on meanwhile (a teardown's Error) is left alone.
    fn revert_turn_start(
        &self,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        turn_id: &str,
        resting: Option<AgentStatus>,
    ) {
        if let Err(e) = self.workspace.unmark_user_turn_started(turn_id) {
            tracing::warn!(error = %e, agent_id, "withdraw user turn start failed");
        }
        {
            let mut statuses = self.statuses.lock();
            if !matches!(statuses.get(agent_id), Some(AgentStatus::Running)) {
                return;
            }
            match resting {
                Some(status) => statuses.insert(agent_id.to_string(), status),
                None => statuses.remove(agent_id),
            };
        }
        if let Ok(record) = self.workspace.agent(agent_id) {
            crate::sandbox::turn_start_reverted(&record);
        }
        let _ = self.status_tx.send(StatusEvent {
            agent_id: agent_id.to_string(),
            status: AgentStatus::Idle,
        });
        // Still owed: the caller holds the message for another try, and
        // closes the turn itself if none is coming (`settle_turn`).
        emit_status(
            ctx.sink.as_ref(),
            agent_id,
            AgentStatus::Idle,
            None,
            self.turn_since(agent_id),
        );
    }

    /// Start an attempt to bring `agent_id`'s process up: the agent goes
    /// `Spawning` under a generation of the attempt's own, both in one step,
    /// so nothing that ends an attempt can land between them. Whatever was
    /// left of an earlier process or attempt is retired by it.
    pub(super) fn begin_launch(&self, ctx: &Arc<EngineCtx>, agent_id: &str) -> Launch {
        let (prev, gen) = {
            let mut statuses = self.statuses.lock();
            let gen = self.bump_generation(agent_id);
            let prev = statuses.insert(agent_id.to_string(), AgentStatus::Spawning);
            (prev, gen)
        };
        tracing::debug!(agent_id = %agent_id, from = ?prev, gen, "agent launch begins");
        self.follow_turn(ctx, agent_id, prev.as_ref(), &AgentStatus::Spawning);
        self.persist_and_emit_status(ctx, agent_id, AgentStatus::Spawning, None);
        Launch {
            agent_id: agent_id.to_string(),
            gen,
        }
    }

    /// Whether `launch` is still the attempt its agent is on and has no
    /// outcome yet: would [`Self::settle_launch`] from it still succeed?
    ///
    /// The status half is the map and the match of the swap in
    /// `settle_launch`, so the two can never disagree. The spawn task asks at
    /// every stage boundary, which is what makes ending an attempt actually
    /// stop its work: without it a timed-out spawn kept cloning, indexing and
    /// attaching repos, and emitting stage events, after `agent:status` had
    /// already gone to `error`.
    ///
    /// The generation half binds the answer to the attempt. Status alone would
    /// say "live" again the moment a *later* attempt went `Spawning` (a resume
    /// after the timeout), letting the abandoned task resume provisioning
    /// against the checkout and process the new attempt owns.
    pub(super) fn launch_is_live(&self, launch: &Launch) -> bool {
        let statuses = self.statuses.lock();
        matches!(statuses.get(&launch.agent_id), Some(AgentStatus::Spawning))
            && self.generation(&launch.agent_id) == launch.gen
    }

    /// Whether something other than `launch` itself ended it: its generation
    /// was retired. A status that left `Spawning` under the launch's own
    /// generation is its process's doing (a turn it started on its own), not
    /// an end to the launch.
    pub(super) fn launch_superseded(&self, launch: &Launch) -> bool {
        self.generation(&launch.agent_id) != launch.gen
    }

    /// Give `launch` its outcome, `Idle` with its process up or `Error` with
    /// the reason, and say whether it took: only while the agent is still
    /// `Spawning` on this attempt, checked and written under one lock. The
    /// launch, its spawn timeout and its failure path all settle through
    /// here, so exactly one of them does, and an attempt that was ended
    /// meanwhile (a stop of its machine, a teardown, a newer attempt) settles
    /// nothing. An attempt that ends without a process is over: its
    /// generation is retired in the same step.
    pub(super) fn settle_launch(
        &self,
        ctx: &Arc<EngineCtx>,
        launch: &Launch,
        to: AgentStatus,
        last_error: Option<String>,
    ) -> bool {
        let agent_id = launch.agent_id.as_str();
        {
            let mut statuses = self.statuses.lock();
            if self.generation(agent_id) != launch.gen
                || !matches!(statuses.get(agent_id), Some(AgentStatus::Spawning))
            {
                return false;
            }
            if to != AgentStatus::Idle {
                self.bump_generation(agent_id);
            }
            statuses.insert(agent_id.to_string(), to.clone());
        }
        self.follow_turn(ctx, agent_id, Some(&AgentStatus::Spawning), &to);
        self.persist_and_emit_status(ctx, agent_id, to, last_error);
        true
    }

    /// End, from outside, whatever attempt `agent_id` is on and leave the
    /// agent at rest: retired and `Idle` in one step, so the attempt settles
    /// nothing afterwards and nothing waits on it. `false` when the agent is
    /// not `Spawning`.
    pub(super) fn rest_launch(&self, ctx: &Arc<EngineCtx>, agent_id: &str) -> bool {
        {
            let mut statuses = self.statuses.lock();
            if !matches!(statuses.get(agent_id), Some(AgentStatus::Spawning)) {
                return false;
            }
            self.bump_generation(agent_id);
            statuses.insert(agent_id.to_string(), AgentStatus::Idle);
        }
        self.follow_turn(
            ctx,
            agent_id,
            Some(&AgentStatus::Spawning),
            &AgentStatus::Idle,
        );
        self.persist_and_emit_status(ctx, agent_id, AgentStatus::Idle, None);
        true
    }

    /// Durable side-effects of a status change: persist to the DB where the
    /// status warrants it, then emit to the frontend. Split out of
    /// `set_status` so a launch's settling (`settle_launch`) can reuse it
    /// after writing the status map under the lock.
    fn persist_and_emit_status(
        &self,
        ctx: &Arc<EngineCtx>,
        agent_id: &str,
        status: AgentStatus,
        last_error: Option<String>,
    ) {
        // Persist durable side-effects: Error stores last_error; Spawning/Running
        // clear stale stopped/error; Idle persists nothing.
        match status {
            AgentStatus::Error => {
                let _ = self.workspace.update_agent_status(
                    agent_id,
                    AgentStatus::Error,
                    last_error.clone(),
                );
            }
            AgentStatus::Spawning | AgentStatus::Running => {
                let _ = self
                    .workspace
                    .update_agent_status(agent_id, status.clone(), None);
            }
            _ => {}
        }
        // Any status but Running ends a run the provider opened on its own,
        // Stopped included: its clock must not survive to a later Idle and
        // count the time the agent spent down.
        let provider_run = (status != AgentStatus::Running)
            .then(|| self.provider_runs.lock().remove(agent_id))
            .flatten();
        // Running starts a turn and any other status ends it, for the sandbox
        // too: a network opened for the turn closes, never left for whatever
        // the next message brings, and the workspace is at rest between turns.
        let record = self.workspace.agent(agent_id).ok();
        if status != AgentStatus::Running {
            crate::sandbox::turn_ended(agent_id, record.as_ref());
        } else if let Some(record) = &record {
            crate::sandbox::turn_started(record);
        }
        // Close the in-flight turn's timer on any terminal state. Idle covers
        // the in-band turn-end and clean process exit; Error covers a crash.
        // A closed turn (started, not native, not the resting Idle at spawn)
        // yields stats we report as `turn_completed`.
        //
        // The stop flag is read here, ahead of the turn-end drain that
        // consumes it (`transition_active` → `drain_message_queue`): every way
        // a turn ends — the in-band terminal event, a per-turn process exit,
        // a managed process exit — reaches this point first.
        if matches!(status, AgentStatus::Idle | AgentStatus::Error) {
            let stop_pending = self.interrupted.lock().contains(agent_id);
            // A turn the provider itself reported as failed (codex
            // `turn.failed`, claude's error `result`, …) lands on Idle — the
            // CLI said why and is resumable — but it did not complete; its
            // message is what the error kind is read from when there is no
            // crash message.
            let in_band = self
                .activities
                .lock()
                .get(agent_id)
                .and_then(|a| a.turn_failure().map(str::to_string));
            let outcome = TurnOutcome::closing(&status, stop_pending, in_band.is_some());
            match self.workspace.mark_user_turn_ended(agent_id, outcome) {
                Ok(Some(turn)) => self.track_turn_completed(
                    agent_id,
                    outcome,
                    turn,
                    last_error.clone().or(in_band),
                ),
                Ok(None) => {
                    if let Some(started_at) = provider_run {
                        if let Err(e) = self.workspace.add_provider_run(agent_id, started_at) {
                            tracing::warn!(error = %e, agent_id, "count provider run failed");
                        }
                    }
                }
                Err(e) => tracing::warn!(error = %e, agent_id, "stamp user turn end failed"),
            }
        }
        // Fan the transition out to in-process subscribers (the workflow
        // scheduler) before the sink emit. `send` errs only when there are no
        // receivers, which is the common case for user-spawned agents — ignore.
        let _ = self.status_tx.send(StatusEvent {
            agent_id: agent_id.to_string(),
            status: status.clone(),
        });
        emit_status(
            ctx.sink.as_ref(),
            agent_id,
            status,
            last_error,
            self.turn_since(agent_id),
        );
    }

    /// Report a completed turn to product telemetry: usage-weighted provider
    /// mix (unlike `agent_spawned`, which only counts starts) plus turn shape
    /// (duration, size, how it ended) and, for a failure, what kind it was
    /// (`turn_error`). All properties are categorical or numeric aggregates —
    /// no prompt content, never the error text. No-op unless consent is on.
    ///
    /// Off the terminal transition's path: the status broadcast and the queue
    /// drain that follow must not wait on the provider version, whose probe is
    /// memoized but, cold, runs one bounded `--version` subprocess. That work
    /// moves to a blocking task, and is skipped outright when the event would
    /// only be dropped.
    fn track_turn_completed(
        &self,
        agent_id: &str,
        outcome: TurnOutcome,
        turn: ClosedTurn,
        error: Option<String>,
    ) {
        if !crate::telemetry::is_enabled() {
            return;
        }
        let (provider, model) = self
            .workspace
            .agent(agent_id)
            .map(|r| (r.provider, r.model))
            .unwrap_or_else(|_| ("unknown".into(), None));
        crate::host::spawn(async move {
            let probed = provider.clone();
            let version =
                tokio::task::spawn_blocking(move || crate::agent::cached_provider_version(&probed))
                    .await
                    .ok()
                    .flatten();
            crate::telemetry::track(
                "turn_completed",
                turn_error::turn_completed_props(
                    &provider,
                    version.as_deref(),
                    model.as_deref(),
                    outcome,
                    &turn,
                    error.as_deref(),
                ),
            );
        });
    }

    /// The live (in-memory) runtime status, if the supervisor is tracking
    /// this agent. `None` once the agent is gone (exited / archived).
    fn live_status(&self, agent_id: &str) -> Option<AgentStatus> {
        self.statuses.lock().get(agent_id).cloned()
    }

    /// Whether the agent is mid-turn (spawning or running), i.e. a new message
    /// can't start a fresh turn right now.
    fn is_busy(&self, agent_id: &str) -> bool {
        matches!(
            self.live_status(agent_id),
            Some(AgentStatus::Spawning | AgentStatus::Running)
        )
    }

    /// The status to report for an agent: the live in-memory value when
    /// present, otherwise the DB-derived at-rest status on the record.
    fn effective_status(&self, agent_id: &str, record: &AgentRecord) -> AgentStatus {
        self.live_status(agent_id)
            .unwrap_or_else(|| record.status.clone())
    }

    /// Lay what only the running engine knows of an agent over its record:
    /// the live Spawning/Running/Idle status in place of the DB-derived one,
    /// which rests at `Idle`, and the turn it has open. Every record handed to
    /// a client goes through here, so a snapshot says what the events do.
    fn overlay_runtime(&self, record: &mut AgentRecord) {
        record.status = self.effective_status(&record.id, record);
        record.turn_since = self.turn_since(&record.id);
        record.error_kind = turn_error::error_kind(&record.status, record.last_error.as_deref())
            .map(str::to_string);
    }

    pub fn current_workspace(&self) -> Option<Workspace> {
        let mut ws = self.workspace.current()?;
        for record in &mut ws.agents {
            self.overlay_runtime(record);
        }
        Some(ws)
    }

    /// A workflow run's step agents (live + archived), with the supervisor's
    /// in-memory runtime status overlaid — the run monitor renders each
    /// attempt's chat from these records.
    pub fn run_agents(&self, run_id: &str) -> Vec<AgentRecord> {
        let mut agents = self.workspace.agents_for_run(run_id);
        for record in &mut agents {
            self.overlay_runtime(record);
        }
        agents
    }

    /// A project's chats of one purpose (see `workspace::PURPOSE_ROADMAP_PM`),
    /// newest first, with runtime status overlaid — the Roadmap tab's chat
    /// picker reads these. They are deliberately absent from the sidebar
    /// snapshot, so this is the only listing that surfaces them.
    pub fn project_chats(&self, project_id: &str, purpose: &str) -> Vec<AgentRecord> {
        let mut chats = self.workspace.chats_for_project(project_id, purpose);
        for record in &mut chats {
            self.overlay_runtime(record);
        }
        chats
    }

    /// One agent by id, with runtime status overlaid. Unlike the workspace
    /// snapshot this answers for hidden records too — purpose-scoped chats and
    /// run-owned steps — which is what lets a cold push-notification open
    /// resolve the chat it names.
    pub fn agent_record(&self, agent_id: &str) -> Option<AgentRecord> {
        let mut record = self.workspace.agent(agent_id).ok()?;
        self.overlay_runtime(&mut record);
        Some(record)
    }

    pub fn add_workspace_repo(&self, repo_path: PathBuf) -> Result<Workspace> {
        self.workspace.add_workspace_repo(repo_path)
    }

    pub fn remove_workspace_repo(&self, repo_path: PathBuf) -> Result<Workspace> {
        self.workspace.remove_workspace_repo(&repo_path)
    }

    /// DB phase of an attach (validates + commits, no filesystem access).
    /// The command layer mutates the folder only after this succeeds and
    /// calls [`Self::undo_attach`] if that later step fails.
    pub fn attach_repo_to_project(
        &self,
        project_id: &str,
        repo_path: &std::path::Path,
    ) -> Result<crate::workspace::AttachOutcome> {
        self.workspace.attach_repo_to_project(project_id, repo_path)
    }

    pub fn undo_attach(&self, outcome: &crate::workspace::AttachOutcome) -> Result<()> {
        self.workspace.undo_attach(outcome)
    }

    pub fn detach_repo_from_project(
        &self,
        project_id: &str,
        repo_path: PathBuf,
    ) -> Result<Workspace> {
        self.workspace
            .detach_repo_from_project(project_id, &repo_path)
    }

    pub fn set_repo_label(&self, repo_path: PathBuf, label: &str) -> Result<Workspace> {
        self.workspace.set_repo_label(&repo_path, label)
    }

    pub fn rename_project(&self, project_id: &str, name: &str) -> Result<Workspace> {
        self.workspace.rename_project(project_id, name)
    }

    /// Delete a project and all of its agents. Busy agents are rejected before
    /// any teardown begins; idle/stopped/archived agents are safe to discard.
    pub fn project_has_running_agents(&self, project_id: &str) -> bool {
        self.workspace
            .agents_for_project(project_id)
            .iter()
            .any(|agent| {
                matches!(
                    self.effective_status(&agent.id, agent),
                    AgentStatus::Spawning | AgentStatus::Running
                )
            })
    }

    pub async fn delete_project(
        self: Arc<Self>,
        workflows: &crate::workflow::service::WorkflowService,
        project_id: &str,
    ) -> Result<ProjectDeleteResult> {
        if !self.deleting_projects.lock().insert(project_id.to_string()) {
            return Err(Error::Other(
                "project deletion is already in progress".into(),
            ));
        }
        let result = self
            .clone()
            .delete_project_inner(workflows, project_id)
            .await;
        self.deleting_projects.lock().remove(project_id);
        result
    }

    async fn delete_project_inner(
        self: Arc<Self>,
        workflows: &crate::workflow::service::WorkflowService,
        project_id: &str,
    ) -> Result<ProjectDeleteResult> {
        // Lock workflow creation/deletion first, then agent startup. Workflow
        // launch releases its lock before its background driver can spawn, and
        // the persisted pending run makes this preflight reject the deletion.
        let _workflow_guard = workflows.lifecycle.lock().await;
        let _agent_guard = self.agent_lifecycle.lock().await;
        let agents = self.workspace.agents_for_project(project_id);
        if agents.iter().any(|agent| {
            matches!(
                self.effective_status(&agent.id, agent),
                AgentStatus::Spawning | AgentStatus::Running
            )
        }) {
            return Err(Error::Other(
                "cannot delete a project while one of its agents is running".into(),
            ));
        }

        let deleted_agent_ids = agents.iter().map(|agent| agent.id.clone()).collect();
        let run_cleanup = workflows.prepare_project_runs_locked(project_id)?;
        let deleted_run_ids = run_cleanup.run_ids().to_vec();

        // Detach every idle runtime, but keep all durable rows and checkouts
        // until the single project + workflow-run transaction commits. A DB
        // failure restores every staged run directory; detached agents can
        // resume lazily, leaving the project fully intact rather than partly
        // deleted. Physical checkout removal is best-effort after commit.
        self.detach_project_agents(&agents);
        if let Err(error) = self.workspace.delete_project(project_id, &deleted_run_ids) {
            run_cleanup.restore();
            return Err(error);
        }
        workflows.finish_project_runs(run_cleanup);
        self.teardown_project_checkouts(&agents).await;
        // The project's toolchain cache: its row is gone, so its root is no
        // longer live, and nothing can race the removal (a re-created project
        // gets a fresh id). Off the runtime and detached, so a registry or a
        // browser worth of `remove_dir_all` neither blocks a worker nor holds
        // the lifecycle locks above, which other projects' spawns wait on.
        // Best-effort like the checkouts; boot's sweep catches what fails.
        if let Some(home) = dirs::home_dir() {
            let project_id = project_id.to_string();
            tokio::task::spawn_blocking(move || {
                crate::sandbox::remove_project_cache(&home, &project_id)
            });
        }

        // A copy's clones of its repositories, which only its rows gave a
        // use. Detached for the same reasons.
        let workspace = self.workspace.clone();
        let copy = project_id.to_string();
        crate::host::spawn(async move { crate::commands::prune_copy(&workspace, &copy).await });

        Ok(ProjectDeleteResult {
            workspace: self.current_workspace().expect("workspace initialized"),
            deleted_agent_ids,
            deleted_run_ids,
        })
    }

    /// Repoint a pinned repo at where the user moved it, then relink the live
    /// checkouts cloned from it: each borrows its history from the old path,
    /// and reads nothing until it names the new one.
    pub fn relocate_repo(&self, old_path: PathBuf, new_path: PathBuf) -> Result<Workspace> {
        let workspace = self.workspace.relocate_repo(&old_path, &new_path)?;
        match self.workspace.live_checkouts() {
            Ok(checkouts) => {
                let moved = checkouts
                    .into_iter()
                    .filter(|(_, source)| *source == new_path)
                    .collect();
                crate::host::spawn(crate::sandbox::provision::relink_checkouts(moved));
            }
            Err(e) => {
                tracing::warn!(error = %e, "skipping the relink of a relocated repo's checkouts")
            }
        }
        Ok(workspace)
    }
}

fn transition_active(sup: &Supervisor, ctx: &Arc<EngineCtx>, agent_id: &str, new: AgentStatus) {
    // Operate on the live in-memory status. A live agent with no entry yet
    // is treated as Spawning (the at-rest derivation).
    let cur = sup.live_status(agent_id).unwrap_or(AgentStatus::Spawning);
    let should_change = matches!(
        cur,
        AgentStatus::Spawning | AgentStatus::Running | AgentStatus::Idle
    ) && cur != new;
    if should_change {
        sup.set_status(ctx, agent_id, new.clone(), None);
        if matches!(new, AgentStatus::Idle) {
            sup.fetch_and_emit_pr_state(ctx.clone(), agent_id.to_string());
            // Turn ended (managed in-band, per-turn exit, or native silence all
            // converge here). Ingest the just-written transcript into
            // session_records. Idempotent + reader-gated, so it's a cheap no-op
            // for agents without a reader.
            sup.trigger_session_sync(ctx.clone(), agent_id.to_string());
            // Opt-in per project (OFF by default): run verification on the
            // agent's checkout so the phone can show its test evidence.
            // Ad-hoc agents only, fire-and-forget, never blocks.
            sup.trigger_turn_end_verification(ctx.clone(), agent_id.to_string());
            drain_pending_respawn(sup, ctx, agent_id);
            drain_message_queue(sup, ctx, agent_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pty_session::{PtySession, PtySpawn};
    use crate::sandbox::KillHandle;
    use crate::workspace::{new_agent_record, TrackedRepo};
    use std::path::Path;
    use std::time::Duration;

    pub(super) fn test_supervisor() -> Supervisor {
        let dir = tempfile::tempdir().unwrap();
        let db = crate::database::init(dir.path()).unwrap();
        Supervisor::new(Arc::new(WorkspaceManager::new(db)))
    }

    /// The spawn task and the spawn watchdog settle through the same cell:
    /// the moment either gives the launch its outcome, the other's liveness
    /// check must flip. That agreement is what makes a timed-out spawn stop at
    /// its next stage boundary instead of working on (and emitting stages)
    /// past `error`.
    #[test]
    fn settling_a_launch_ends_its_liveness() {
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        let sup = test_supervisor();
        let launch = sup.begin_launch(&ctx, "a1");

        assert!(sup.launch_is_live(&launch));
        assert!(sup.settle_launch(
            &ctx,
            &launch,
            AgentStatus::Error,
            Some("Spawn timed out".into())
        ));
        assert!(!sup.launch_is_live(&launch));
        // And the losing side (here the spawn task's own promotion) fails to
        // settle too: the predicate and the swap can't disagree.
        assert!(!sup.settle_launch(&ctx, &launch, AgentStatus::Idle, None));
        assert_eq!(sup.status_of("a1"), Some(AgentStatus::Error));
    }

    /// The timed-out attempt's task outlives its outcome, and a resume puts
    /// the agent back into `Spawning` while it is still running. Status alone
    /// would call that stale task live again, and let it provision over the
    /// new attempt's checkout, or fail the new attempt with its own late
    /// error: the attempt's generation is what keeps it dead.
    #[test]
    fn a_stale_launch_stays_dead_across_a_resume() {
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        let sup = test_supervisor();
        let stale = sup.begin_launch(&ctx, "a1");
        assert!(sup.settle_launch(
            &ctx,
            &stale,
            AgentStatus::Error,
            Some("Spawn timed out".into())
        ));

        let resumed = sup.begin_launch(&ctx, "a1");

        assert!(!sup.launch_is_live(&stale));
        assert!(sup.launch_superseded(&stale));
        assert!(!sup.settle_launch(&ctx, &stale, AgentStatus::Error, Some("late".into())));
        assert!(sup.launch_is_live(&resumed));
        assert_eq!(sup.status_of("a1"), Some(AgentStatus::Spawning));
    }

    /// A launch ended from outside is at rest at once and settles nothing
    /// when it comes back, whichever way it went.
    #[test]
    fn a_launch_put_to_rest_settles_nothing_afterwards() {
        let (ctx, _sink, _dir) = crate::host::ctx::test_ctx();
        let sup = test_supervisor();
        let launch = sup.begin_launch(&ctx, "a1");

        assert!(sup.rest_launch(&ctx, "a1"));
        assert_eq!(sup.status_of("a1"), Some(AgentStatus::Idle));
        assert!(sup.launch_superseded(&launch));
        assert!(!sup.settle_launch(&ctx, &launch, AgentStatus::Error, Some("late".into())));
        assert!(!sup.settle_launch(&ctx, &launch, AgentStatus::Idle, None));
        assert_eq!(sup.status_of("a1"), Some(AgentStatus::Idle));
        // Nothing is launching any more, so there is nothing to put to rest.
        assert!(!sup.rest_launch(&ctx, "a1"));
    }

    /// Manual/local check (macOS-only, `#[ignore]`d so it's off the Linux CI
    /// path). Reproduces the real spawn topology — PTY child is `sandbox-exec`,
    /// which runs a process that itself spawns a child — and proves
    /// `shutdown()` takes down the *whole* tree, not just the leader, so
    /// quitting can't orphan a grandchild (e.g. a bash/MCP process claude
    /// spawned). Run with:
    ///   cargo test --lib shutdown_kills_sandbox_exec_grandchild -- --ignored --nocapture
    #[test]
    #[ignore]
    #[cfg(target_os = "macos")]
    fn shutdown_kills_sandbox_exec_grandchild() {
        use std::time::Instant;

        fn alive(pid: i32) -> bool {
            nix::sys::signal::kill(nix::unistd::Pid::from_raw(pid), None).is_ok()
        }

        let sup = test_supervisor();
        let dir = tempfile::tempdir().unwrap();
        let pidfile = dir.path().join("pids");

        // sandbox-exec execs the shell in-place (so $$ is the PTY's direct
        // child), and the shell backgrounds a `sleep` in the same process
        // group — the stand-in for a child claude spawns. We record both pids.
        let script = format!(
            "echo leader=$$ > '{pf}'; sleep 1000 & echo child=$! >> '{pf}'; wait",
            pf = pidfile.display()
        );
        let pty = PtySession::spawn(
            PtySpawn {
                program: Path::new("/usr/bin/sandbox-exec"),
                args: &[
                    "-p".to_string(),
                    "(version 1)(allow default)".to_string(),
                    "/bin/sh".to_string(),
                    "-c".to_string(),
                    script,
                ],
                cwd: dir.path(),
                env: &[],
                cols: 80,
                rows: 24,
                env_remove: &[],
                kill_plan: KillHandle::ProcessGroup,
                after_exit: None,
            },
            |_| {},
            |_| {},
        )
        .unwrap();
        sup.shells.lock().insert(
            "agent".to_string(),
            shell::ShellSlot::Open {
                gen: 0,
                session: pty,
            },
        );

        // Wait for both pids to be recorded by the spawned tree.
        let (mut leader, mut child) = (0i32, 0i32);
        let start = Instant::now();
        while (leader == 0 || child == 0) && start.elapsed() < Duration::from_secs(5) {
            if let Ok(s) = std::fs::read_to_string(&pidfile) {
                for line in s.lines() {
                    if let Some(p) = line.strip_prefix("leader=") {
                        leader = p.trim().parse().unwrap_or(0);
                    }
                    if let Some(p) = line.strip_prefix("child=") {
                        child = p.trim().parse().unwrap_or(0);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        assert!(leader != 0 && child != 0, "failed to capture pids");
        assert!(
            alive(leader) && alive(child),
            "both processes should be running before shutdown"
        );
        eprintln!("before shutdown: leader={leader} alive, child={child} alive");

        sup.shutdown();

        let start = Instant::now();
        while (alive(leader) || alive(child)) && start.elapsed() < Duration::from_secs(5) {
            std::thread::sleep(Duration::from_millis(50));
        }
        eprintln!(
            "after shutdown:  leader={leader} {}, child={child} {}",
            if alive(leader) { "ALIVE" } else { "dead" },
            if alive(child) { "ALIVE" } else { "dead" },
        );
        assert!(
            !alive(leader),
            "sandbox-exec leader survived shutdown (pid {leader})"
        );
        assert!(
            !alive(child),
            "grandchild survived shutdown (pid {child}) — orphaned!"
        );
    }

    #[test]
    fn shutdown_kills_live_children_and_drains_maps() {
        use std::sync::mpsc;

        let sup = test_supervisor();
        let dir = tempfile::tempdir().unwrap();
        let (exit_tx, exit_rx) = mpsc::channel();

        // A long-lived child parked in the shells map. Its on_exit callback
        // fires only when the process actually dies (the waiter thread's
        // child.wait() returns), so receiving on exit_rx proves shutdown
        // killed it rather than leaving it orphaned.
        let pty = PtySession::spawn(
            PtySpawn {
                program: Path::new("/bin/sh"),
                args: &["-c".to_string(), "while :; do sleep 0.1; done".to_string()],
                cwd: dir.path(),
                env: &[],
                cols: 80,
                rows: 24,
                env_remove: &[],
                kill_plan: KillHandle::ProcessGroup,
                after_exit: None,
            },
            |_| {},
            move |_exit| {
                let _ = exit_tx.send(());
            },
        )
        .unwrap();
        sup.shells.lock().insert(
            "agent".to_string(),
            shell::ShellSlot::Open {
                gen: 0,
                session: pty,
            },
        );

        sup.shutdown();

        // The child must have been killed (its waiter reports the exit)...
        exit_rx
            .recv_timeout(Duration::from_secs(5))
            .expect("shutdown should kill the live shell child");
        // ...and every live-process map must be drained.
        assert!(sup.shells.lock().is_empty());
        assert!(sup.agents.lock().is_empty());
        assert!(sup.runs.lock().is_empty());
    }

    pub(super) fn record_with_status(id: &str, status: AgentStatus) -> AgentRecord {
        let mut record = new_agent_record(
            id.to_string(),
            id.to_string(),
            "claude".to_string(),
            TrackedRepo {
                repo_path: PathBuf::from("/r"),
                subdir: "repo".to_string(),
                branch: None,
                parent_branch: None,
                pr_base: None,
                base_sha: None,
                pr_number: None,
                pr_url: None,
                pr_title: None,
                pr_state: None,
                label: None,
                adopted_checkout: None,
            },
            String::new(),
        );
        record.status = status;
        record
    }

    /// Stand a process in for every launch of `id` from here on: one that
    /// appends whatever it is handed to the file returned, so a test can
    /// take a launch all the way through and read what reached the agent.
    /// `login_expires_at_ms` is the host token each would have launched on.
    pub(super) fn scripted_process(
        sup: &Supervisor,
        id: &str,
        dir: &Path,
        login_expires_at_ms: Option<i64>,
    ) -> PathBuf {
        let handed = dir.join(format!("{id}-handed.log"));
        let script = format!("cat >> '{}'", handed.display());
        let cwd = dir.to_path_buf();
        sup.scripted.lock().insert(
            id.to_string(),
            Arc::new(move || {
                Agent::over_process(
                    Path::new("/bin/sh"),
                    &["-c".to_string(), script.clone()],
                    &cwd,
                    login_expires_at_ms,
                    |_| {},
                )
            }),
        );
        handed
    }

    /// How many times `text` was handed to a [`scripted_process`], once it
    /// has been at least `at_least` times; panics if it never is.
    pub(super) async fn handed(log: &Path, text: &str, at_least: usize) -> usize {
        for _ in 0..300 {
            let count = std::fs::read_to_string(log)
                .unwrap_or_default()
                .matches(text)
                .count();
            if count >= at_least {
                return count;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        panic!("`{text}` never reached the process {at_least} time(s)");
    }

    /// A git repo with one commit at `<dir>/<name>`, standing in for a checkout.
    pub(super) async fn committed_repo(dir: &Path, name: &str) -> PathBuf {
        let repo = dir.join(name);
        std::fs::create_dir(&repo).unwrap();
        crate::git::init_repo(&repo).await.unwrap();
        for (key, value) in [("user.email", "t@example.com"), ("user.name", "Tester")] {
            crate::git::run_git(&repo, &["config", key, value], "config")
                .await
                .unwrap();
        }
        std::fs::write(repo.join("a.txt"), b"base").unwrap();
        crate::git::commit_all(&repo, "base").await.unwrap();
        repo
    }

    /// An idle agent `id` working in `checkouts`, one tracked repo each, for
    /// the caller to `add_agent`. Adopted, so they resolve as given rather than
    /// under the checkouts root; each is registered as a repo so it can be
    /// tracked.
    pub(super) fn record_in_checkouts(
        sup: &Supervisor,
        id: &str,
        checkouts: &[PathBuf],
    ) -> AgentRecord {
        let mut record = record_with_status(id, AgentStatus::Idle);
        let template = record.repos[0].clone();
        record.repos = checkouts
            .iter()
            .enumerate()
            .map(|(i, checkout)| {
                sup.workspace.add_workspace_repo(checkout.clone()).unwrap();
                TrackedRepo {
                    repo_path: checkout.clone(),
                    subdir: format!("repo-{i}"),
                    adopted_checkout: Some(checkout.clone()),
                    ..template.clone()
                }
            })
            .collect();
        record
    }

    /// A `--shared` clone of `source` at `<dir>/<name>`, the shape of every
    /// checkout, with an identity to commit with.
    pub(super) async fn checkout_of(source: &Path, dir: &Path, name: &str) -> PathBuf {
        let dest = dir.join(name);
        let (source, dest_str) = (source.to_str().unwrap(), dest.to_str().unwrap());
        crate::git::run_git(dir, &["clone", "-q", "--shared", source, dest_str], "clone")
            .await
            .unwrap();
        for (key, value) in [("user.email", "t@example.com"), ("user.name", "Tester")] {
            crate::git::run_git(&dest, &["config", key, value], "config")
                .await
                .unwrap();
        }
        dest
    }

    /// Add workspace `id`, with a checkout of each of `sources` at
    /// `checkouts`.
    pub(super) fn workspace_of(
        sup: &Supervisor,
        id: &str,
        sources: &[&PathBuf],
        checkouts: &[PathBuf],
    ) {
        let mut record = record_in_checkouts(sup, id, checkouts);
        for (repo, source) in record.repos.iter_mut().zip(sources) {
            sup.workspace
                .add_workspace_repo(source.to_path_buf())
                .unwrap();
            repo.repo_path = source.to_path_buf();
        }
        sup.workspace.add_agent(&mut record).unwrap();
    }

    /// The checkpoint refs pinned in `checkout`.
    pub(super) async fn pins(checkout: &Path) -> Vec<String> {
        let out = crate::git::run_git(
            checkout,
            &[
                "for-each-ref",
                "--format=%(refname)",
                "refs/fletch/checkpoints/",
            ],
            "for-each-ref",
        )
        .await
        .unwrap();
        String::from_utf8_lossy(&out.stdout)
            .lines()
            .map(str::to_string)
            .collect()
    }

    #[test]
    fn effective_status_falls_back_to_record_when_absent() {
        let sup = test_supervisor();
        // No in-memory entry → use the record's (DB-derived) status.
        let record = record_with_status("yosemite", AgentStatus::Spawning);
        assert_eq!(
            sup.effective_status("yosemite", &record),
            AgentStatus::Spawning
        );

        let stopped = record_with_status("dolomites", AgentStatus::Stopped);
        assert_eq!(
            sup.effective_status("dolomites", &stopped),
            AgentStatus::Stopped
        );
    }

    #[test]
    fn effective_status_prefers_in_memory_value() {
        let sup = test_supervisor();
        sup.statuses
            .lock()
            .insert("yosemite".to_string(), AgentStatus::Running);
        // Record derives Spawning, but the live map says Running — the
        // in-memory value wins.
        let record = record_with_status("yosemite", AgentStatus::Spawning);
        assert_eq!(
            sup.effective_status("yosemite", &record),
            AgentStatus::Running
        );
    }

    #[test]
    fn live_status_reflects_inserted_value() {
        let sup = test_supervisor();
        assert_eq!(sup.live_status("yosemite"), None);
        sup.statuses
            .lock()
            .insert("yosemite".to_string(), AgentStatus::Running);
        assert_eq!(sup.live_status("yosemite"), Some(AgentStatus::Running));
    }

    #[test]
    fn project_running_check_detects_running_agent() {
        let sup = Arc::new(test_supervisor());
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        std::fs::create_dir_all(repo.join(".git")).unwrap();
        sup.workspace.add_workspace_repo(repo.clone()).unwrap();
        let project_id = sup.current_workspace().unwrap().projects[0]
            .project_id
            .clone();
        let tracked = TrackedRepo {
            repo_path: repo,
            subdir: "repo".into(),
            branch: None,
            parent_branch: None,
            pr_base: None,
            base_sha: None,
            pr_number: None,
            pr_url: None,
            pr_title: None,
            pr_state: None,
            label: None,
            adopted_checkout: None,
        };
        let mut record = new_agent_record(
            "yosemite".into(),
            "agent".into(),
            "claude".into(),
            tracked,
            "task".into(),
        );
        sup.workspace.add_agent(&mut record).unwrap();
        sup.statuses
            .lock()
            .insert(record.id.clone(), AgentStatus::Running);

        assert!(sup.project_has_running_agents(&project_id));
        assert_eq!(sup.current_workspace().unwrap().projects.len(), 1);
        assert_eq!(sup.current_workspace().unwrap().agents.len(), 1);
    }
}
