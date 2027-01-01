// Pure lookups and per-agent state derivations over the store shape
// (AppState/Workspace/DraftAgent). Type-only store import, erased at compile
// time, so there's no runtime cycle.

import type { AgentRecord, AgentStatus, FolderGrantsUpdate, Workspace } from "../api";
import type { AppState, DraftAgent } from "../store";
import { withoutAgentDrafts } from "../store/editorDrafts";

/** An agent's record, wherever it lives: the sidebar snapshot, or the
 *  off-sidebar registry for chats the snapshot deliberately omits (Roadmap PM
 *  chats — see `registerOffSidebarAgents`). Every by-id lookup goes through
 *  here, so hidden chats get the same provider-correct treatment as any other:
 *  falling back to the default adapter would silently mis-render a codex or
 *  cursor chat's transcript. */
export function agentRecord(state: AppState, agentId: string) {
  return state.workspace?.agents.find((a) => a.id === agentId) ?? state.offSidebarAgents[agentId];
}

export function providerFor(state: AppState, agentId: string): string | undefined {
  return agentRecord(state, agentId)?.provider;
}

/** Whether an agent is working right now — the one busy signal every surface
 *  renders from (sidebar rail, composer strip, code panel, run thread).
 *
 *  The host's word is the truth, and it says two things. Its status: `running`
 *  while a turn is in flight, whoever started it, and `spawning` while the
 *  process it needs is coming up. And the turn it has open (`turnStartedAt`,
 *  see `helpers/turn`): from the moment a message is accepted to the agent
 *  back at rest, which holds through the rest of a process just launched for
 *  a held message, where the status alone reads idle.
 *
 *  The only thing this client adds is its own send that the host has not
 *  answered yet (`sending`), so the UI reads "working" from the click rather
 *  than from the round trip.
 *
 *  The status is the store's record's when the store has one — that is what
 *  `agent:status` patches (see `patchAgentRecord`), so it is never behind a
 *  copy a component holds. `fallbackStatus` is for a record the store does not
 *  carry at all: a run's step agents, fetched separately. */
export function isAgentBusy(
  state: AppState,
  agentId: string,
  fallbackStatus?: AgentStatus,
): boolean {
  const status = agentRecord(state, agentId)?.status ?? fallbackStatus;
  return (
    status === "running" ||
    status === "spawning" ||
    state.turnStartedAt[agentId] !== undefined ||
    state.sending[agentId] === true
  );
}

export type AgentPatch = Partial<AgentRecord> | ((a: AgentRecord) => Partial<AgentRecord>);

/** Patch an agent's record wherever the store holds it — the workspace
 *  snapshot for a sidebar agent, the off-sidebar registry for a Roadmap chat —
 *  as a state patch. The one path for every `agent:*` event, so a chat the
 *  snapshot omits follows the same status, title and model changes a sidebar
 *  agent does. Touches only the registries that hold the record. */
export function patchAgentRecord(
  state: AppState,
  agentId: string,
  patch: AgentPatch,
): Partial<AppState> {
  const apply = (a: AgentRecord): AgentRecord => ({
    ...a,
    ...(typeof patch === "function" ? patch(a) : patch),
  });
  const out: Partial<AppState> = {};
  const ws = state.workspace;
  if (ws?.agents.some((a) => a.id === agentId)) {
    out.workspace = { ...ws, agents: ws.agents.map((a) => (a.id === agentId ? apply(a) : a)) };
  }
  const off = state.offSidebarAgents[agentId];
  if (off) out.offSidebarAgents = { ...state.offSidebarAgents, [agentId]: apply(off) };
  return out;
}

/** Apply a folder grant/revoke result — the reply, or `agent:folder-grants`
 *  from any client — as a state patch: the agent's grants, and whether the
 *  change waits for its running turn to end (`folderChangeWaiting`). */
export function applyFolderGrantsUpdate(
  state: AppState,
  agentId: string,
  update: FolderGrantsUpdate,
): Partial<AppState> {
  return {
    ...patchAgentRecord(state, agentId, { folder_grants: update.folder_grants }),
    folderChangeWaiting: { ...state.folderChangeWaiting, [agentId]: update.applies_at_turn_end },
  };
}

/** The primary repo path for an agent (`repos[0]`), used to scope
 *  project-level slash-command discovery. Undefined for an unknown agent. */
export function repoPathFor(state: AppState, agentId: string): string | undefined {
  return agentRecord(state, agentId)?.repos[0]?.repo_path;
}

/** A per-turn agent captures its session id on its first turn (e.g. agy reads
 *  it from disk at turn-end), but the id only reaches the live frontend via a
 *  full `getWorkspace`. True when an agent's turn just landed yet its session
 *  id is still missing locally — the cue to re-fetch, since the history load
 *  keys off it (`useHistoryLoad`). False once present, to avoid per-turn
 *  re-fetch. */
export function needsSessionIdRefresh(workspace: Workspace | null, agentId: string): boolean {
  const agent = workspace?.agents.find((a) => a.id === agentId);
  return !!agent && !agent.session_id;
}

/** Names held by open drafts — the only reserved names the backend can't see
 *  for itself, since a draft isn't persisted until it spawns. Everything else
 *  taken is a live agent, which `allocate_draft_name` reads from the DB.
 *
 *  This used to also fold in `workspace.agents`, but that list carries archived
 *  agents (History reads the same one), so every archive permanently burned a
 *  slot in the ~300-name pool and pushed new workspaces onto `-2` suffixes.
 *  Sending agents at all was the mistake — the DB already knows which are
 *  live, so the frontend no longer gets a say. */
export function draftNames(drafts: DraftAgent[]): string[] {
  return drafts.map((d) => d.name);
}

/** Drop an agent's entries from a repo-scoped map: the plain `id` key (the
 *  primary repo) plus any `id::subdir` composite keys a multi-repo agent's
 *  per-repo fetches and bulk polls wrote (see `checkoutKey` in store/git). */
function dropScopedEntries<T>(map: Record<string, T>, id: string): Record<string, T> {
  const prefix = `${id}::`;
  return Object.fromEntries(
    Object.entries(map).filter(([key]) => key !== id && !key.startsWith(prefix)),
  );
}

/** The agents the snapshot `next` says have ended since `prev`: live there,
 *  archived or gone here. Whoever ended them — this window, a paired phone, the
 *  host's own idle sweep — so the state kept for one never waits for a click
 *  made here to be dropped. Ids are landmark names the host recycles, and what
 *  an ended agent leaves behind is what the next agent of that name would be
 *  shown with (its merged PR, its diff).
 *
 *  Archived means the host said so: a row this window has only hidden while
 *  its own archive is confirmed (no `archived_at` yet) still counts as live,
 *  and the snapshot that confirms it is the one that ends it. A `spawning`
 *  record missing from `next` is left alone: a snapshot read just before the
 *  spawn committed doesn't know the agent yet, and is not word that it ended. */
export function endedAgentIds(prev: Workspace | null, next: Workspace): string[] {
  if (!prev) return [];
  const archived = (a: AgentRecord) => !!a.archive?.archived_at;
  const after = new Map(next.agents.map((a) => [a.id, a]));
  return prev.agents
    .filter((a) => {
      if (archived(a)) return false;
      const now = after.get(a.id);
      return now ? archived(now) : a.status !== "spawning";
    })
    .map((a) => a.id);
}

/** `dropAgentEntries` for each of `ids`, as one state patch. */
export function dropAgentsEntries(
  state: AppState,
  ids: readonly string[],
  hostId: string,
): Partial<AppState> {
  let patch: Partial<AppState> = {};
  for (const id of ids) {
    patch = { ...patch, ...dropAgentEntries({ ...state, ...patch }, id, hostId) };
  }
  return patch;
}

/** Strip an agent's entries from every ephemeral per-agent map, returning just
 *  the pruned maps as a state patch (the caller layers on workspace /
 *  selectedAgentId). Shared by discard and archive, by a snapshot that shows an
 *  agent ended elsewhere (`endedAgentIds`), and by a spawn, whose agent starts
 *  with none of what an earlier holder of its name left — dropping these is
 *  safe because History re-loads an archived agent's transcript fresh from
 *  disk. `hostId` is the environment the agent is on: of the maps here only
 *  `editorDrafts` is shared between hosts, which reuse agent ids. */
export function dropAgentEntries(state: AppState, id: string, hostId: string): Partial<AppState> {
  const { [id]: _log, ...managedLogs } = state.managedLogs;
  const { [id]: _loading, ...transcriptLoading } = state.transcriptLoading;
  const { [id]: _loaded, ...transcriptLoaded } = state.transcriptLoaded;
  const { [id]: _sending, ...sending } = state.sending;
  const { [id]: _label, ...busyLabel } = state.busyLabel;
  const { [id]: _started, ...turnStartedAt } = state.turnStartedAt;
  const { [id]: _usage, ...usage } = state.usage;
  // The git/PR/delegation maps are checkout-scoped: a multi-repo agent also
  // holds `id::subdir` keys, which must not outlive it.
  const gitStates = dropScopedEntries(state.gitStates, id);
  const gitBlocked = dropScopedEntries(state.gitBlocked, id);
  const prStates = dropScopedEntries(state.prStates, id);
  const prChecks = dropScopedEntries(state.prChecks, id);
  const prComments = dropScopedEntries(state.prComments, id);
  const prSets = dropScopedEntries(state.prSets, id);
  const delegations = dropScopedEntries(state.delegations, id);
  const delegationNotices = dropScopedEntries(state.delegationNotices, id);
  const autopilot = dropScopedEntries(state.autopilot, id);
  // The mirrored history goes with the agent it describes: once the row is
  // gone there is no surface left to read it from (the host keeps its own).
  const autopilotLog = dropScopedEntries(state.autopilotLog, id);
  const { [id]: _short, ...gitShortstats } = state.gitShortstats;
  const { [id]: _seed, ...composerSeeds } = state.composerSeeds;
  const { [id]: _draft, ...composerDrafts } = state.composerDrafts;
  // Drop the unseen-results flag too: otherwise archiving/discarding an agent
  // that finished while unviewed leaves an orphaned key behind with no row to
  // select, which would keep the app-icon badge count nonzero forever.
  const { [id]: _seen, ...unseenResults } = state.unseenResults;
  // Drop the remembered right-rail tab so an archived/discarded agent's UI
  // state doesn't outlive it as a stale key for the rest of the session.
  const { [id]: _tab, ...rightPanelTabs } = state.rightPanelTabs;
  // An off-sidebar record (a Roadmap PM chat) is per-agent state like the rest:
  // once the agent is gone, keeping it would leave a lookup resolving to a
  // workspace that no longer exists.
  const { [id]: _offSidebar, ...offSidebarAgents } = state.offSidebarAgents;
  // Background tasks (sub-agents, background bash) die with the agent's process.
  const { [id]: _tasks, ...backgroundTasks } = state.backgroundTasks;
  // A code undo names the agent's checkouts, which go with it; a recycled name
  // must not inherit it.
  const { [id]: _undo, ...codeUndo } = state.codeUndo;
  // A folder change waiting on the agent's turn dies with its process.
  const { [id]: _waiting, ...folderChangeWaiting } = state.folderChangeWaiting;
  // Edits the file editor kept for a file's next opening: the files go with
  // the agent, and a recycled name must not open one onto them.
  const editorDrafts = withoutAgentDrafts(state.editorDrafts, hostId, id);
  return {
    editorDrafts,
    offSidebarAgents,
    folderChangeWaiting,
    backgroundTasks,
    codeUndo,
    managedLogs,
    transcriptLoading,
    transcriptLoaded,
    sending,
    busyLabel,
    turnStartedAt,
    usage,
    gitStates,
    gitBlocked,
    gitShortstats,
    prStates,
    prChecks,
    prComments,
    prSets,
    composerSeeds,
    composerDrafts,
    delegations,
    delegationNotices,
    autopilot,
    autopilotLog,
    unseenResults,
    rightPanelTabs,
  };
}
