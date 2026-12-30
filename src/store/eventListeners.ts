// Store-internal wiring for the app slice: settings/account hydration, the
// backend event-listener registration layer (every `on*` subscription folded
// into store state), and the foreground resync. Split out of app.ts so that
// module stays just the slice (state + actions). The listeners and the resync
// run once per host: this desktop's from `init`, each paired host's when its
// client is created (`startHost` in ./hostScope), each over that host's own
// engine and scoped `set` / `get`.

import { getAdapter, type RawEvent } from "@/adapters";
import { isTaskEvent } from "@/adapters/shared/backgroundTasks";
import { hasUsage, usageFromRecords } from "@/adapters/usage";
import type { Api, Events } from "@/api";
import type { Engine } from "@/api/engine";
import type { UnlistenFn } from "@/api/transport";
import { isCommitAction } from "@/components/RightPanel/primaryActions";
import {
  type AgentPatch,
  agentRecord,
  applyEvent,
  applyFolderGrantsUpdate,
  beginUsageRead,
  carryForwardStoreOnly,
  dischargeSending,
  foldLiveUsage,
  followTurn,
  isAgentBusy,
  mergeUserTurns,
  mirrorSentTurn,
  needsSessionIdRefresh,
  patchAgentRecord,
  persistLiveReasoning,
  persistLiveUsage,
  providerFor,
  recordWorkspaceUsage,
  reduceRecords,
  settleLiveUsage,
} from "@/helpers";
import { errorKindPatch, needsSignIn } from "@/helpers/signIn";
import { pushShellOutput } from "@/pty/buffers";
import { decodeBase64 } from "@/pty/decode";
import { getOrCreateAccount, toProfile } from "@/storage/accounts";
import {
  DEFAULT_LEFT_WIDTH,
  DEFAULT_RIGHT_WIDTH,
  parseDraftBaseBranches,
  parseFeatures,
  parseNewDraftSelection,
  parsePaneWidth,
  parseProviderFlags,
  parseRoadmapBoardWidth,
  parseShortcutOverrides,
  type ThemeMode,
} from "@/storage/preferences";
import { getAllSettings } from "@/storage/settings";
import { REVIEW_AGENT_KEY, REVIEW_ON_PR_OPEN_KEY } from "@/store/review";
import { notify } from "@/util/notify";
import { playSound, type SoundKind } from "@/util/sound";
import { reduceInstallEvent } from "./agentInstall";
import { type EnvironmentId, environmentEntry, LOCAL_ENVIRONMENT_ID } from "./environments";
import { applyHostSettingChange, hydrateHostSettings } from "./hostSettings";
import { interruptedAgents, shouldTell, toldAgents } from "./interrupted";
import {
  applyPrChecksChanged,
  applyPrSetEntryChanged,
  applyPrStateChanged,
  applyPrThreadsChanged,
  prWriteOrderOf,
} from "./prEvents";
import { refreshWorkspace } from "./refreshWorkspace";
import type { AppSlice, SliceCreator } from "./types";
import { applyBoxSetupEvent } from "./workspaceTypes";

type AppSet = Parameters<SliceCreator<AppSlice>>[0];
type AppGet = Parameters<SliceCreator<AppSlice>>[1];

// "Watching" an agent means its window holds focus AND its chat is on screen:
// its host is the one on screen, and in it the agent is selected — or, for an
// off-sidebar chat (a Roadmap PM chat), which can never be `selectedAgentId`,
// its owning surface reports it via `attendedChatId`. Out-of-app signals
// (chime + native notification) fire only when you're NOT watching — otherwise
// you already see the update.
const watchingChat = (hostId: EnvironmentId, get: AppGet, agentId: string) =>
  document.hasFocus() &&
  get().activeEnvironmentId === hostId &&
  (get().selectedAgentId === agentId || get().attendedChatId === agentId);

const agentName = (get: AppGet, agentId: string) => agentRecord(get(), agentId)?.name ?? "Agent";

// Signal an out-of-app event for an agent the user isn't watching: the event's
// sound and a native notification, each unless muted in settings.
const signalAway = (
  hostId: EnvironmentId,
  get: AppGet,
  agentId: string,
  title: string,
  sound: SoundKind,
) => {
  if (watchingChat(hostId, get, agentId)) return;
  if (get().soundEnabled) playSound(sound);
  if (get().notifyEnabled) notify(title, agentName(get, agentId));
};

// Errors always signal, like needed input — but once per failure (see
// `shouldTell`), however many ways the failure reports itself.
const signalError = (hostId: EnvironmentId, get: AppGet, agentId: string, title: string) => {
  if (shouldTell(toldAgents(hostId), agentId, "failure")) {
    signalAway(hostId, get, agentId, title, "error");
  }
};

// An agent that needs a sign-in asks for its user, as a question does.
const signalSignIn = (hostId: EnvironmentId, get: AppGet, agentId: string) => {
  if (shouldTell(toldAgents(hostId), agentId, "sign-in")) {
    signalAway(hostId, get, agentId, "Sign in to continue", "alert");
  }
};

// Patch a single agent's record wherever the store holds it and commit it —
// the workspace snapshot and the off-sidebar registry alike (see
// `patchAgentRecord`). No-op for a record the store doesn't have.
const patchAgent = (_get: AppGet, set: AppSet, agentId: string, patch: AgentPatch) => {
  set((state) => patchAgentRecord(state, agentId, patch));
};

// Load persisted settings from the DB and hydrate the matching UI state.
// First launch / DB-not-ready is non-fatal — defaults stand in.
export const hydrateSettings = async (engine: Engine, set: AppSet) => {
  try {
    const s = await getAllSettings();
    const {
      provider: newDraftProvider,
      model: newDraftModel,
      customAgentId: newDraftCustomAgentId,
    } = parseNewDraftSelection(s.newDraftSelection);
    set({
      theme: (s.theme as ThemeMode) || "dark",
      codeTheme: s.codeTheme || "quorum",
      accent: s.accent || "copper",
      features: parseFeatures(s.features),
      // Opt-out chime: only an explicit "false" mutes it.
      soundEnabled: s.soundEnabled !== "false",
      // Opt-out native notifications: only an explicit "false" disables them.
      notifyEnabled: s.notifyEnabled !== "false",
      providerFlags: parseProviderFlags(s.providers),
      newDraftProvider,
      newDraftModel,
      newDraftCustomAgentId,
      lastRepoPath: s.lastRepoPath || undefined,
      draftBaseByRepo: parseDraftBaseBranches(s.draftBaseBranches),
      roadmapThreadOpen: s.roadmapThreadOpen !== "false",
      gitCommitAction: isCommitAction(s.gitCommitAction) ? s.gitCommitAction : "agent-commit-pr",
      onboardingComplete: s.onboardingComplete === "true",
      // Telemetry is opt-out: only an explicit "false" disables it. The key is
      // snake_case (not camelCase like its peers) on purpose: it's backend-
      // owned — written by the `set_telemetry_enabled` Rust command, never by a
      // frontend `setSetting` — so we read it as `s.telemetry_enabled`. Don't
      // switch a caller to `setSetting("telemetryEnabled", …)`: that's a
      // different key and the toggle would silently stop working.
      telemetryEnabled: s.telemetry_enabled !== "false",
      // Opt-out, backend-owned (`set_crash_reports_enabled`): only "false" disables.
      crashReportsEnabled: s.crash_reports_enabled !== "false",
      // Opt-out, backend-owned (`set_keep_awake_on_power`): only "false" disables.
      keepAwakeOnPower: s.keep_awake_on_power !== "false",
      // The local dictation engine is opt-in and backend-owned (written by
      // `set_dictation_engine`): only an explicit "whisper" selects it, which
      // matches Rust's `whisper::parse_enabled`.
      dictationEngineEnabled: s.dictation_engine === "whisper",
      // Opt-out, backend-owned (`set_dictation_auto_stop`): only "false" disables.
      dictationAutoStop: s.dictation_auto_stop !== "false",
      // Auto-open the welcome tour for new users (no completion flag yet).
      onboardingOpen: s.onboardingComplete !== "true",
      // Panel layout — restore the user's last splitter widths and collapse state.
      leftCollapsed: s.leftCollapsed === "true",
      rightCollapsed: s.rightCollapsed === "true",
      leftWidth: parsePaneWidth(s.leftWidth, DEFAULT_LEFT_WIDTH),
      rightWidth: parsePaneWidth(s.rightWidth, DEFAULT_RIGHT_WIDTH),
      // Absent until the Roadmap splitter is dragged for the first time; null
      // keeps the even split.
      roadmapBoardWidth: parseRoadmapBoardWidth(s.roadmapBoardWidth),
      // Keyboard rebindings; an id missing from the map is on its defaults.
      shortcutOverrides: parseShortcutOverrides(s.shortcutOverrides),
      // Admin unlocks the Developer settings section in production. Opt-in:
      // only an explicit "true" in the `admin` settings row grants it.
      admin: s.admin === "true",
      // The local reviewer: opt-out on PR open (only "false" turns it off),
      // and the custom agent picked for it ("" = the host's "Reviewer" default).
      // Snake_case keys because the host reads the same rows (`review::*`).
      reviewOnPrOpen: s[REVIEW_ON_PR_OPEN_KEY] !== "false",
      reviewAgentId: s[REVIEW_AGENT_KEY] || "",
    });
  } catch {
    // First launch or DB not ready — defaults are fine.
  }
  // The host-owned keys (alerts, sweep, sandbox, publishing, provider binaries)
  // belong to the engine, not to this client's table: read apart from the
  // client's own preferences above, and each paired host's again on every
  // handshake (`environmentReconnected`).
  await hydrateHostSettings(engine, set).catch(() => {});
};

// Load (or lazily create) the single local account profile. Non-fatal — the
// Account screen shows empty fields until a save succeeds.
export const hydrateAccount = async (api: Api, set: AppSet) => {
  try {
    const row = await getOrCreateAccount();
    set({ account: toProfile(row) });
  } catch {
    // Non-fatal — Account screen shows empty fields until a save succeeds.
  }
  // The profile's fallback. Not awaited by the caller's critical path either:
  // a git that cannot answer leaves the surfaces on their empty state.
  try {
    set({ gitIdentity: await api.gitIdentity() });
  } catch {
    // Non-fatal — see above.
  }
  // Whether the environment has switched reporting off under the two toggles.
  try {
    set({ reportingDisabledByEnv: await api.reportingDisabledByEnv() });
  } catch {
    // Non-fatal — the toggles then show the settings as stored.
  }
};

// Every engine-event subscription this module holds, per host, in the order it
// was made — what `detachEventListeners` takes down when a host is forgotten.
//
// The subscriptions pinned to this desktop that `registerLocalListeners` makes
// are deliberately NOT collected: they are this machine's, and nothing about a
// paired host coming or going changes them.
const attached = new Map<EnvironmentId, UnlistenFn[]>();

// Subscribe to every event stream of `engine`'s host, folding each into that
// host's state through `set` / `get`.
export const registerEventListeners = async (engine: Engine, set: AppSet, get: AppGet) => {
  const { api, events, hostId } = engine;
  const mine: UnlistenFn[] = [];
  attached.set(hostId, mine);
  // Each subscription is still awaited in order — the transport's `on` resolves
  // once the stream is live, and an event arriving before the next listener is
  // registered would otherwise be missed. One that resolves after the host was
  // detached is taken straight down again.
  const bind = async (subscribe: Promise<UnlistenFn>) => {
    const off = await subscribe;
    if (attached.get(hostId) === mine) mine.push(off);
    else await Promise.resolve(off()).catch(() => {});
  };

  await bind(
    events.onShellOutput((e) => {
      pushShellOutput(hostId, e.agent_id, decodeBase64(e.bytes));
    }),
  );

  await bind(
    events.onAgentEvent((e) => {
      const ev = e.event as RawEvent;
      // Claude's own word on a compaction (started / ended / failed), which
      // outlives the turn that asked for it — see store/compaction.
      get().observeCompactionEvent(e.agent_id, ev);
      // A held permission prompt the backend forwarded for a human to answer
      // (Claude's AskUserQuestion / ExitPlanMode). Record request_id ↔
      // tool_use_id so the widget can answer it; this is control plane, not a
      // transcript event, so don't feed the reducer. The agent is paused awaiting input — the
      // composer stays disabled (busy) and ChatView hides the "thinking" dots.
      if (ev?.type === "control_request") {
        const req = (ev as { request?: Record<string, unknown> }).request;
        const requestId = (ev as { request_id?: string }).request_id;
        const toolUseId = req?.tool_use_id;
        if (req?.subtype === "can_use_tool" && typeof toolUseId === "string" && requestId) {
          // Only signal on the transition into "blocked": a turn can forward
          // several prompts at once (parallel tool calls), and one notification
          // for the batch beats one per prompt.
          const wasIdle = !Object.keys(get().pendingToolUse[e.agent_id] ?? {}).length;
          set((state) => ({
            pendingToolUse: {
              ...state.pendingToolUse,
              [e.agent_id]: {
                ...(state.pendingToolUse[e.agent_id] ?? {}),
                [toolUseId]: requestId,
              },
            },
          }));
          // The only out-of-app signal this widget has ever had.
          if (wasIdle) signalAway(hostId, get, e.agent_id, "Needs your input", "alert");
        }
        return;
      }
      // Background task lifecycle (sub-agents, background Bash) — `system`
      // events that keep arriving after the turn ends. Control plane like the
      // above: the chat reducer ignores `system`, so they never reach it.
      if (ev?.type === "system" && isTaskEvent(ev)) {
        get().applyBackgroundTaskEvent(e.agent_id, ev);
        return;
      }
      // A provider without those events (cursor) derives the same lifecycle
      // from its own tool events — fed through the same reducer, and the event
      // still reaches the chat below as the tool call it is.
      const derived = getAdapter(providerFor(get(), e.agent_id)).taskEvents?.(ev) ?? [];
      for (const task of derived) get().applyBackgroundTaskEvent(e.agent_id, task);
      let turnEnded = false;
      let turnFailed = false;
      set((state) => {
        const result = applyEvent(state, e.agent_id, e.event as RawEvent);
        turnEnded = result.turnEnded;
        turnFailed = result.turnFailed;
        return result.patch;
      });
      // Capture usage that lives only on the live stream (cursor) into
      // session_records so it folds like every other agent (see persistLiveUsage).
      void persistLiveUsage(api, get, set, e.agent_id, e.event as RawEvent);
      // And the usage a stream reports ahead of its records (claude): fold it
      // in now, so the context badge moves during the turn.
      foldLiveUsage(hostId, get, set, e.agent_id, e.event as RawEvent);
      // Codex rollout files encrypt reasoning text, so retain the readable live
      // event as a compiled record and merge it back at its rollout item on replay.
      void persistLiveReasoning(api, get, e.agent_id, e.event as RawEvent);
      // A turn can't end with prompts still held — clear any stale entries
      // (e.g. an interrupt that denied a pending question).
      if (turnEnded && get().pendingToolUse[e.agent_id]) {
        set((state) => ({
          pendingToolUse: { ...state.pendingToolUse, [e.agent_id]: {} },
        }));
      }
      // Side effect lives here, at the call-site, rather than inside the pure
      // updater: chime when an agent turn lands successfully. Skip it if the
      // user stopped this agent — the turn_end is just the killed process
      // flushing its final event, not a real completion.
      if (turnEnded) {
        // `delete` returns true when the agent was interrupted; consume the
        // flag once and gate both the chime and the unseen-results marker on
        // a genuine completion (a manual stop is neither).
        if (!interruptedAgents(hostId).delete(e.agent_id)) {
          // Notify (sound + native) when you're NOT watching this agent —
          // skipped when you already are, see signalAway. "Needs your input"
          // and failures always signal; a finished turn only if the user kept
          // that alert on.
          if (turnFailed) signalError(hostId, get, e.agent_id, "Turn failed");
          else if (get().notifyTurnComplete)
            signalAway(hostId, get, e.agent_id, "Turn complete", "success");
          // Flag results for review on any agent the user isn't currently
          // looking at — this is the only signal for research-only turns that
          // leave no diff behind. An agent is looked at when it is selected
          // and its host is the one on screen: a host left in the background
          // keeps its selection, and its selected agent finishing there is as
          // unseen as any other. Cleared when the agent is selected, or its
          // host comes back on screen with it selected (`markResultsSeen`).
          // Never set for a purpose-tagged chat: it has no sidebar row to show
          // the dot on, and the only clearing paths (`selectAgent`, discard)
          // are unreachable from its surface — the key would pin the dock
          // badge forever.
          const lookedAt =
            get().activeEnvironmentId === hostId && get().selectedAgentId === e.agent_id;
          if (!lookedAt && !agentRecord(get(), e.agent_id)?.purpose) {
            set((state) => ({
              unseenResults: { ...state.unseenResults, [e.agent_id]: true },
            }));
          }
        }
      }
    }),
  );

  // A turn's transcript was ingested into session_records: replace the
  // ephemeral live render with the canonical one (richer — e.g. tool results
  // the live stream dropped). No-op if nothing was stored.
  await bind(
    events.onSessionRecordsAppended((e) => {
      const id = e.agent_id;
      void (async () => {
        try {
          // Before the read: it can land after a later one, and calls that stream
          // in while it runs are not in its records (see settleLiveUsage).
          const read = beginUsageRead(hostId, id);
          const [records, turns] = await Promise.all([
            api.readSessionRecords(id),
            api.readUserTurns(id),
          ]);
          if (records.length === 0) return;
          const provider = providerFor(get(), id);
          const rebuilt = mergeUserTurns(reduceRecords(provider, records), turns);
          // Re-attach store-only items the rebuild would drop: optimistic
          // follow-ups (until the transcript catches up) and command output
          // (/doctor, /cost, blocked-command notices — which persist). See
          // carryForwardStoreOnly.
          const items = carryForwardStoreOnly(rebuilt, get().managedLogs[id] ?? []);
          const usage = usageFromRecords(provider, records);
          // Only overwrite when records carried usage — cursor folds usage
          // live, so an empty records result must not wipe it.
          const settled = hasUsage(usage) ? settleLiveUsage(hostId, id, usage, read) : null;
          set((state) => ({
            managedLogs: { ...state.managedLogs, [id]: items },
            usage: settled ? { ...state.usage, [id]: settled } : state.usage,
          }));
          // After the usage above: a compaction that has ended shows as
          // compacted in the same render it stops showing as compacting.
          get().observeCompactionRecords(id);
          if (hasUsage(usage)) {
            // Via agentRecord, not the workspace snapshot: an off-sidebar chat's
            // spend belongs to its project like anyone else's.
            void recordWorkspaceUsage(api, id, agentRecord(get(), id)?.project_id, usage);
          }
          // The first turn captures the agent's session id in the DB; pull it
          // into the live workspace so its history loads on a later mount
          // without a reload. Only when still missing locally — avoids per-turn
          // re-fetch.
          if (needsSessionIdRefresh(get().workspace, id)) {
            await refreshWorkspace(engine, set);
          }
        } catch {
          // Non-critical refresh; the next load picks up the records.
        }
      })();
    }),
  );

  // Transcript-ingest health changed for an agent. A degraded status
  // (no_root / format_drift) is stored per-agent and surfaced as a
  // non-blocking banner in the chat view; `healthy` clears it (deletes the
  // key, mirroring how `unseenResults` treats an absent key as the good state).
  await bind(
    events.onSessionSyncHealth((e) => {
      set((state) => {
        const syncHealth = { ...state.syncHealth };
        if (e.status === "healthy") {
          delete syncHealth[e.agent_id];
        } else {
          syncHealth[e.agent_id] = {
            status: e.status,
            provider: e.provider,
            version: e.version,
          };
        }
        return { syncHealth };
      });
    }),
  );

  await bind(
    events.onAgentBranch((e) => {
      patchAgent(get, set, e.agent_id, (a) => ({
        repos: a.repos.map((r) => (r.subdir === e.subdir ? { ...r, branch: e.branch } : r)),
      }));
    }),
  );

  await bind(
    events.onAgentRepoAdded((e) => {
      patchAgent(get, set, e.agent_id, (a) => ({ repos: [...a.repos, e.repo] }));
    }),
  );

  // The host owns every delegation's lifecycle; this window mirrors it, so it
  // shows the same label at the same moment as every other client.
  await bind(
    events.onDelegationChanged((e) => {
      get().applyDelegationChange(e);
    }),
  );

  // Autopilot runs on the host too; its rows, its switches and its history are
  // mirrored the same way.
  await bind(
    events.onAutopilotState((e) => {
      get().applyAutopilotState(e);
    }),
  );
  await bind(
    events.onAutopilotSwitches((e) => {
      get().applyAutopilotSwitches(e);
    }),
  );
  await bind(
    events.onAutopilotEvent((e) => {
      get().applyAutopilotEvent(e);
    }),
  );
  // The local review loop runs on the host as well; its per-checkout state is
  // mirrored the same way (its findings arrive as `pr:threads_changed`).
  await bind(
    events.onReviewChanged((e) => {
      get().applyReviewChanged(e);
    }),
  );

  await bind(
    events.onAgentTask((e) => {
      patchAgent(get, set, e.agent_id, { task: e.task });
    }),
  );

  await bind(
    events.onAgentTitle((e) => {
      patchAgent(get, set, e.agent_id, { title: e.title });
    }),
  );

  // The agent asked for attention on purpose (its `notify` op), so it shows
  // whether or not the chat is on screen — the mute still applies. The body
  // falls back to the agent's name so the notification says who sent it.
  await bind(
    events.onAgentNotify((e) => {
      if (!get().notifyEnabled) return;
      notify(e.title, e.body || agentName(get, e.agent_id));
    }),
  );

  await bind(
    events.onAgentEffort((e) => {
      patchAgent(get, set, e.agent_id, { effort: e.effort });
    }),
  );

  await bind(
    events.onAgentModel((e) => {
      patchAgent(get, set, e.agent_id, { model: e.model });
    }),
  );

  await bind(
    events.onAgentFolderGrants((e) => {
      set((state) => applyFolderGrantsUpdate(state, e.agent_id, e));
    }),
  );

  await bind(
    events.onAgentStatus((e) => {
      // A new turn starting clears any stale stop-suppression flag: if the
      // killed process never flushed a turn_end, this ensures the next genuine
      // completion still chimes.
      if (e.status === "running") interruptedAgents(hostId).delete(e.agent_id);
      // A folder change held for the turn's end is being applied once the turn
      // is over (the relaunch follows at once): nothing is left to apply now.
      if (e.status !== "running" && get().folderChangeWaiting[e.agent_id]) {
        set((state) => ({
          folderChangeWaiting: { ...state.folderChangeWaiting, [e.agent_id]: false },
        }));
      }
      // Delivering the agent's next turn retires a rewind's code undo point
      // (undoing after it would discard that turn's work too), so re-ask
      // whether one is left. Any other change to the code (the terminal, an
      // editor) ends it as well: the backend checks the code
      // is as the restore left it on every ask, and again before undoing.
      if (e.status === "running" && e.agent_id in get().codeUndo) {
        void get().refreshCodeUndo(e.agent_id);
      }
      // A spawn retry can fail again without ever reaching `running`, so a new
      // attempt re-arms the error signal too.
      if (e.status === "running" || e.status === "spawning") toldAgents(hostId).delete(e.agent_id);
      // A crash or failed spawn. A user stop is `stopped`, never `error`, and
      // an agent that needs a sign-in has not failed.
      if (needsSignIn(e)) {
        signalSignIn(hostId, get, e.agent_id);
      } else if (e.status === "error") {
        signalError(hostId, get, e.agent_id, "Agent error");
      }
      // This Mac just found an account without a usable login: every surface
      // that lists its accounts (the composer's warning, the pickers) says so
      // now. A paired host's failure says nothing about this Mac's logins.
      if (hostId === LOCAL_ENVIRONMENT_ID && needsSignIn(e)) {
        void get().refreshProviderAuth();
      }
      // The process is gone, and its sub-agents with it: whatever tasks we held
      // as running can no longer report, so drop them rather than strand them.
      // `idle` is NOT a clear — background tasks outlive the main turn.
      if (e.status === "stopped" || e.status === "error") {
        get().clearBackgroundTasks(e.agent_id);
      }
      get().observeCompactionStatus(e.agent_id, e.status);
      set((state) => {
        // Read before the record changes: was it working, by every measure the
        // UI goes by, when this status arrived?
        const wasBusy = isAgentBusy(state, e.agent_id);
        const prevStatus = agentRecord(state, e.agent_id)?.status;
        // The record itself, in whichever registry holds it — a Roadmap chat is
        // not in the workspace snapshot but follows status the same way.
        const record = patchAgentRecord(state, e.agent_id, (a) => ({
          status: e.status,
          last_error: e.last_error ?? a.last_error,
          // A status re-announced without its error (a turn settled at rest)
          // keeps the kind it had; any other status has no failure to name.
          ...errorKindPatch(e),
        }));
        // The turn the host has open as of this status (helpers/turn): what
        // every surface reads "working" and its clock from.
        const turnStartedAt = followTurn(state.turnStartedAt, e.agent_id, e.status, e.turn_since);
        // Any spawn stage we were showing belongs to a spawn that has now
        // ended, one way or the other (`spawning` itself is the only status
        // the label outlives).
        const spawnStage = { ...state.spawnStage };
        if (e.status !== "spawning") delete spawnStage[e.agent_id];
        // This client's send is answered by the status it produced (the rule
        // lives in helpers/sending, shared with the phone). The slash label
        // lives for the whole turn: it goes with any status that isn't the
        // turn running — except the resting `idle` of a spawn the send
        // triggered, which the turn has yet to follow.
        const sending = dischargeSending(state.sending, e.agent_id, prevStatus, e.status);
        const spawnResting = e.status === "idle" && prevStatus === "spawning";
        const busyLabel = { ...state.busyLabel };
        if (e.status !== "spawning" && e.status !== "running" && !spawnResting) {
          delete busyLabel[e.agent_id];
        }
        return {
          ...record,
          managedLogs:
            e.status === "stopped" && wasBusy
              ? {
                  ...state.managedLogs,
                  [e.agent_id]: [
                    ...(state.managedLogs[e.agent_id] ?? []),
                    {
                      kind: "notice",
                      subtype: "info",
                      text: "Agent was interrupted.",
                    },
                  ],
                }
              : state.managedLogs,
          sending,
          busyLabel,
          turnStartedAt,
          spawnStage,
        };
      });
    }),
  );

  // Which step of a fresh spawn is running. Dropped once the record says the
  // spawn is over, so a stage that crossed paths with the terminal status (the
  // spawn watchdog can fire mid-stage) can't resurrect the label. An agent we
  // don't have yet is kept: the first stages can beat the refetch this spawn's
  // `workspace:changed` triggered, and its `agent:status` still clears the key.
  await bind(
    events.onSpawnProgress((e) => {
      set((state) => {
        const agent = state.workspace?.agents.find((a) => a.id === e.agent_id);
        if (agent && agent.status !== "spawning") return {};
        return {
          spawnStage: {
            ...state.spawnStage,
            [e.agent_id]: { stage: e.stage, detail: e.detail },
          },
        };
      });
    }),
  );

  // A user message the host accepted, from whichever client sent it — this
  // window, a paired phone, a git-action trigger. Mirror it so the chat reads
  // the same on every device; our own send is already in the log under its
  // turnId (see workspace.sendMessage) and is skipped. The Running status the
  // message produces lands right after, on every client alike.
  await bind(
    events.onTurnSent((e) => {
      set((state) => {
        const prev = state.managedLogs[e.agent_id] ?? [];
        const next = mirrorSentTurn(prev, e);
        if (next === prev) return {};
        return { managedLogs: { ...state.managedLogs, [e.agent_id]: next } };
      });
    }),
  );

  // A turn opened, with the host's own timestamp for it: the instant its
  // message was accepted, which is also the start the finished turn's duration
  // is measured from, so the strip and the footer never disagree. From here
  // the host is carrying the turn, and this client's `sending` bridge for it
  // has done its job.
  await bind(
    events.onTurnStarted((e) => {
      set((state) => {
        const { [e.agent_id]: _answered, ...sending } = state.sending;
        return {
          turnStartedAt: { ...state.turnStartedAt, [e.agent_id]: e.started_at },
          sending,
        };
      });
    }),
  );

  // Archive / restore reshape `repos` and `archive` on the record,
  // which `agent:status` alone doesn't cover. The backend emits this
  // small ping after either operation; we reload the workspace.
  await bind(
    events.onWorkspaceChanged(async () => {
      await refreshWorkspace(engine, set);
    }),
  );

  // The idle sweep archived something while nobody asked it to; say what went
  // and where to get it back, through the same native-notification path the
  // turn signals use (and the same mute).
  await bind(
    events.onWorkspaceAutoArchived((e) => {
      if (!get().notifyEnabled || e.names.length === 0) return;
      const n = e.names.length;
      notify(
        `Archived ${n} idle workspace${n === 1 ? "" : "s"}`,
        `${e.names.join(", ")}. Restore from History.`,
      );
    }),
  );

  await bind(
    events.onPublishApprovalRequested((request) => {
      // The backend blocks on this until it is answered or its timeout denies it —
      // see `receivePublishApproval`, which decides whether to answer or prompt.
      get().receivePublishApproval(request);
    }),
  );

  await bind(
    events.onPublishApprovalResolved((e) => {
      // The question is over — answered on another device, answered from a host
      // terminal, or refused because nobody answered in time. Take the prompt
      // down; answering it now could not reach the agent anyway. Our own answer
      // already dropped it, so this is a no-op then.
      get().resolvePublishApproval(e);
    }),
  );

  // A VM holding a connection for an answer (the `ask` posture), and the hold
  // ending: the same two-event shape as the publish approval.
  await bind(events.onBoxEgressRequested((prompt) => get().receiveEgressPrompt(prompt)));
  await bind(events.onBoxEgressResolved((e) => get().resolveEgressPrompt(e)));

  // The host-side PR watcher's events (and a push's or turn end's state read).
  // These are what keep the PR badges, checks and comments current — the
  // webview no longer polls them (store/gitSync) — for every agent and each of
  // its repos, panel open or not. Each lands on its checkout's key, stamped so
  // a read already in flight can't roll it back (store/prEvents). The first
  // three are the checkout's focused PR; `pr:set_entry_changed` is the rest of
  // its set, and a host that does not advertise it predates PR sets.
  await bind(
    events.onPrStateChanged((e) => {
      const env = environmentEntry(hostId);
      const wholeSet =
        env.kind === "remote" && !env.protocol?.events.includes("pr:set_entry_changed");
      set((s) => applyPrStateChanged(prWriteOrderOf(hostId), s, e, wholeSet));
    }),
  );
  await bind(
    events.onPrChecksChanged((e) => set((s) => applyPrChecksChanged(prWriteOrderOf(hostId), s, e))),
  );
  await bind(
    events.onPrThreadsChanged((e) =>
      set((s) => applyPrThreadsChanged(prWriteOrderOf(hostId), s, e)),
    ),
  );
  await bind(
    events.onPrSetEntryChanged((e) =>
      set((s) => applyPrSetEntryChanged(prWriteOrderOf(hostId), s, e)),
    ),
  );

  // A host-owned setting was written — here, on another desktop, or from a
  // phone. Folded over what was read, so Settings follows without a refetch.
  // (Project settings are per page; each section subscribes for its project.)
  await bind(events.onSettingsChanged((e) => applyHostSettingChange(hostId, set, e)));
  // Provider limits are rows about this Mac, written by its own engine (an
  // agent's stream, a usage scan, a Refresh), so they follow the local engine
  // whichever host's listeners these are — and only this desktop's own set
  // subscribes, or a paired host's would fold every change a second time.
  if (hostId === LOCAL_ENVIRONMENT_ID) {
    await bind(
      events.onLocalSettingsChanged((e) => get().applyProviderLimitsChange(e.key, e.value)),
    );
  }

  // App-wide run tracking. The RunPanel unmounts when its tab isn't active, so
  // its own subscription can't keep the Run tab's dot or the sidebar's chip
  // right from another tab — this always-on listener feeds `runs`. Phase and
  // port land in one update, so no render sees `running` beside a port the run
  // never got. `run:port` is read only for a host from before `port` rode
  // `run:state` (the store tells by the missing revision): nothing orders it
  // against this stream, which carries the same port on a current host.
  await bind(events.onRunState((e) => get().applyRunState(e.agent_id, e)));
  await bind(events.onRunPort((e) => get().applyRunPort(e.agent_id, e)));

  // The box sandbox: the image install and the tools builds for the Developer
  // pane's setup line, each box's phase for the workspace capsule, and the
  // connections the egress proxy refused for the toast. Allowed connections
  // are routine. A phase change also moves the default workspace type, so the
  // composer's picker on screen re-reads its options.
  await bind(events.onBoxImage((image) => applyBoxSetupEvent(get, { image })));
  await bind(events.onBoxTools((tools) => applyBoxSetupEvent(get, { tools })));
  await bind(events.onBoxState((state) => applyBoxSetupEvent(get, { state })));
  await bind(events.onBoxList(() => void get().refreshBoxVms()));
  await bind(
    events.onBoxEgress((e) => {
      if (!e.allowed) get().receiveBoxEgress(e);
    }),
  );
};

/** The subscriptions pinned to this desktop, registered once and never taken
 *  down: which agent CLIs are installing is a property of this machine, not of
 *  the engine the UI happens to be driving (see `onLocal` in api/events).
 *
 *  Registered app-wide (not per surface) so onboarding's agents step and
 *  Settings › Providers read the same run — and so a pane unmounting
 *  mid-install doesn't lose its output. */
export const registerLocalListeners = async (events: Events, set: AppSet) => {
  await events.onAgentInstallState((e) => {
    set((s) => ({ installs: reduceInstallEvent(s.installs, e) }));
  });
};

/** Drop every engine-event subscription made for `hostId`. The local-pinned
 *  ones `registerLocalListeners` made stay: they are this desktop's mic, its
 *  provider CLIs and its own installs. */
export const detachEventListeners = async (hostId: EnvironmentId) => {
  const off = attached.get(hostId) ?? [];
  attached.delete(hostId);
  // A transport's unsubscribe is synchronous for a remote client and a round
  // trip for Tauri; awaited together, so the host is quiet once this resolves.
  await Promise.all(off.map((fn) => Promise.resolve(fn()).catch(() => {})));
};

// Reconcile against the backend's authoritative status when the window comes
// back to the foreground. Live `agent:status` events are the steady-state path,
// but a single event missed while the OS had the webview backgrounded would
// otherwise strand a row's status (e.g. a sidebar agent stuck "idle" while it's
// actually running) until its next transition. The refetch is cheap and
// `get_workspace` overlays live in-memory status, so it's authoritative — and
// every busy surface derives from that status, so one refetch corrects them all.
// Set up per host, over that host's engine; answers with what takes it down.
export const setupResync = (engine: Engine, set: AppSet, get: AppGet): (() => void) => {
  const { api } = engine;
  let resyncInFlight = false;
  // The records the snapshot omits — Roadmap chats — are re-read by project
  // from the same host, so a status they missed has a way back too. Each fresh
  // list settles its own `sending` flags (see `registerOffSidebarAgents`).
  const refreshOffSidebarAgents = async () => {
    const byProject = new Map<string, string>();
    for (const a of Object.values(get().offSidebarAgents)) {
      if (a.purpose && !a.archive) byProject.set(a.project_id, a.purpose);
    }
    await Promise.all(
      [...byProject].map(([projectId, purpose]) =>
        api
          .listProjectChats(projectId, purpose)
          .then((rows) => get().registerOffSidebarAgents(rows))
          .catch(() => {}),
      ),
    );
  };
  const resyncWorkspace = async () => {
    if (resyncInFlight) return;
    resyncInFlight = true;
    try {
      // The PR badges too: they follow the host watcher's events, and an event
      // missed while the window was in the background has no other way back.
      // The host watcher periodically re-verifies closed PRs too, so this cheap
      // snapshot seed still recovers a reopen even if this client missed its
      // event; launch, reconnect and environment switch ask for a live look.
      await Promise.all([
        refreshWorkspace(engine, set),
        refreshOffSidebarAgents(),
        get().loadAllPrStatus(),
      ]);
    } catch {
      // Best-effort; the next event or resync recovers.
    } finally {
      resyncInFlight = false;
    }
  };
  const onVisible = () => {
    if (!document.hidden) void resyncWorkspace();
  };
  const onFocus = () => void resyncWorkspace();
  document.addEventListener("visibilitychange", onVisible);
  window.addEventListener("focus", onFocus);
  return () => {
    document.removeEventListener("visibilitychange", onVisible);
    window.removeEventListener("focus", onFocus);
  };
};
