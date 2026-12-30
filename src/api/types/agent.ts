import type { DiffStats } from "./git";

export type AgentStatus = "spawning" | "running" | "idle" | "stopped" | "error";

/** The `error_kind` of a failure only a sign-in by the user ends: the agent's
 *  provider account has no usable login. Mirrors the engine's
 *  `turn_error::AUTH`. */
export const SIGN_IN_ERROR = "auth";

/** What a forked workspace's checkouts start from: `clean` — the parent's base
 *  branch; `current` — the parent's code now; `at_message` — the code as the
 *  anchor message's reply left it (message forks only). The last two copy the
 *  code faithfully, commits as commits and uncommitted work as uncommitted.
 *  Mirrors the backend `ForkCode`. */
export type ForkCode = "clean" | "current" | "at_message";

/** How a forked session's agent knows the parent conversation up to the
 *  fork's anchor: `full` — it resumes the whole conversation natively, as its
 *  own transcript (providers with a transcript writer only); `summary` — it is
 *  told a summary of it. Either way the chat shows that history. Mirrors the
 *  backend `ForkContext`. */
export type ForkContext = "full" | "summary";

/** What a rewind to just before a message puts back. Mirrors the backend
 *  `RewindScope`. */
export type RewindScope = "conversation" | "code" | "both";

/** A commit a code restore takes off its checkout's branch. `pushed`: origin
 *  has it, so the branch's next push has to force. */
export interface LeavingCommit {
  sha: string;
  subject: string;
  pushed: boolean;
}

/** One checkout in a `RestoreReport`. */
export interface RepoRestore {
  subdir: string;
  /** The branch that goes back with HEAD; null when HEAD is detached. */
  branch: string | null;
  /** The message's checkpoint; null leaves this checkout as it is. */
  checkpoint: string | null;
  /** Newest first. */
  leaving: LeavingCommit[];
}

/** What restoring the code as of a message does to each of an agent's
 *  checkouts: previewed before, and reported after. The undo point a restore
 *  leaves is the backend's (`undoCodeRestore`). Mirrors the backend
 *  `RestoreReport`. */
export interface RestoreReport {
  repos: RepoRestore[];
}

/** What a rewind did. `conversation_error` says why the conversation couldn't
 *  follow a code restore that already happened, which can still be undone. */
export interface RewindOutcome {
  code: RestoreReport | null;
  conversation_error: string | null;
}

/** Where an agent's session branches off an earlier one: the parent session
 *  and the exclusive record seq below which it shows the parent's history.
 *  Mirrors the backend `SessionLineage`. */
export interface SessionLineage {
  parent_session_id: string;
  cut_seq: number;
}

export interface TrackedRepo {
  repo_path: string;
  subdir: string;
  branch?: string | null;
  /** The branch the checkout was forked from; never rewritten. */
  parent_branch?: string | null;
  /** The focused PR's base when known — in a stack, the branch below rather
   *  than `parent_branch`. The base the checkout is reviewed against is
   *  `pr_base ?? parent_branch`; `GitState.parent_branch` already resolves it. */
  pr_base?: string | null;
  /** Bound PR identity + last persisted snapshot (see prSnapshot in
   *  util/prState.ts). Written by the backend on every successful PR fetch;
   *  what the UI renders when GitHub or the checkout is unavailable. */
  pr_number?: number | null;
  pr_url?: string | null;
  pr_title?: string | null;
  pr_state?: string | null;
  /** The repo's display label within its project ("Frontend"); null falls
   *  back to the folder basename. Denormalized from the repos table. */
  label?: string | null;
}

export interface ArchivedRepoSnapshot {
  repo_path: string;
  subdir: string;
  branch_name?: string | null;
  branch_tip_sha?: string | null;
  parent_branch?: string | null;
  parent_branch_sha?: string | null;
  diff_stats: DiffStats;
}

export interface ArchiveMetadata {
  archived_at: string;
  repos: ArchivedRepoSnapshot[];
  diff_stats: DiffStats;
}

export interface AgentRecord {
  id: string;
  /** Project this agent belongs to. Used to scope project-level
   *  settings (e.g. Run panel overrides). */
  project_id: string;
  name: string;
  /** Which CLI backend powers this agent (claude, codex, ...). Maps to
   *  the TS adapter registered under the same id. */
  provider: string;
  /** Repos this agent has checkouts in. Always non-empty;
   *  `repos[0]` is the primary (the workspace repo at spawn). */
  repos: TrackedRepo[];
  task: string;
  status: AgentStatus;
  session_id?: string | null;
  /** Set when the agent's session continues an earlier conversation (a fork),
   *  whose history it shows before its own. */
  lineage?: SessionLineage | null;
  created_at: string;
  last_error?: string | null;
  /** What kind of failure `last_error` is while `status` is `error`
   *  (`SIGN_IN_ERROR`, or a failure of the process: `crash`, `timeout`, …).
   *  Runtime state the host lays over the record. Absent from a host before
   *  it, which reads as a failure of the process. */
  error_kind?: string | null;
  /** When the turn the agent owes its user began, epoch millis; null while it
   *  owes none. Runtime state the host lays over the record, like `status`.
   *  Absent from a host before it (see `helpers/turn`). */
  turn_since?: number | null;
  /** Set when the agent has been archived. Live agents have null. */
  archive?: ArchiveMetadata | null;
  /** Claude's session-level reasoning effort (`--effort <level>`), chosen at
   *  spawn. Null for agents where effort wasn't set or isn't session-scoped. */
  effort?: string | null;
  /** Model chosen at spawn. Null/undefined means the provider CLI default. */
  model?: string | null;
  /** The custom agent this session was spawned from (null for a built-in
   *  spawn). Used to show the custom agent's name/color in the sidebar. */
  custom_agent_id?: string | null;
  /** Sandbox engine stamped at creation ("sandbox-exec" | "box"; a workspace
   *  of a retired engine keeps its "docker" | "podman" and refuses to start)
   *  and kept for the agent's life — a settings change never re-engines it. Null for
   *  agents created before engine selection existed (they run sandbox-exec). */
  sandbox_engine?: string | null;
  /** The cloud provider (`CloudProviderStatus.id`) whose machine the
   *  workspace's box runs on, stamped at creation; its `sandbox_engine` is
   *  `box` all the same. Null or absent for a workspace on this Mac. */
  cloud_provider?: string | null;
  /** Folders on the user's machine granted to this agent, live at their own
   *  paths (read-only unless `writable`). Every engine applies them at launch;
   *  changing them relaunches the agent on its own session. Empty for most
   *  agents; absent from a host that predates folder grants. */
  folder_grants?: FolderGrant[];
  /** The provider account (Settings › Providers) the agent's turns run under.
   *  Stamped at creation: the composer's pick, else the active account.
   *  Changing the active account moves every agent; `switchAgentAccount` (the
   *  composer's account strip) moves one until the next such change.
   *  Null for the CLI's own default account. */
  account?: string | null;
  /** The GitHub issue this workspace was started from (bare issue number as
   *  text), set by the Home inbox's "Start work". Null for a normal spawn. */
  issue_ref?: string | null;
  /** What this workspace is for, when a surface other than the sidebar owns it
   *  (see [`ROADMAP_PM_PURPOSE`]). Null — the normal case — is a sidebar agent.
   *  Tagged workspaces are absent from the `get_workspace` snapshot entirely;
   *  they arrive through `listProjectChats`. */
  purpose?: string | null;
  /** A short title for the work, written by the agent via the `set_title`
   *  mailbox op once it knows what the user wants. Null until then; the
   *  sidebar subtitle falls back to the first line of `task`. */
  title?: string | null;
  /** The workflow run that owns this agent, when it is a run's step agent.
   *  Null for a user's agent. */
  owner_run_id?: string | null;
}

/** `workspaces.purpose` for a Roadmap project-manager chat — a manual chat that
 *  lives only on a project's Roadmap tab, never in the sidebar (which is for
 *  feature-development agents and workflow runs). Mirrors the backend's
 *  `workspace::PURPOSE_ROADMAP_PM`; the backend also denies these workspaces the
 *  publish ops, so a PM chat can read the code but never ship it. */
export const ROADMAP_PM_PURPOSE = "roadmap-pm";

/** A pinned repo joined with its owning project. `name` is the project's
 *  user-editable display name (defaults to the folder basename, survives
 *  rename/relocate); `project_id` addresses the project for rename/relocate +
 *  per-project settings. `label` names this repo within a multi-repo project
 *  ("Frontend", "Gateway"); null falls back to the folder basename. */
export interface ProjectRef {
  path: string;
  name: string;
  project_id: string;
  label: string | null;
  /** The repository builds a macOS or iOS app, so the automatic engine choice
   *  keeps its agents on this Mac (Rust `sandbox::placement::looks_native`,
   *  decided by the host per snapshot). Absent from a host that predates it. */
  native_app?: boolean;
  /** The project's icon, by hash: fetch it with `projectIconGet` when this
   *  changes. Null (or absent, from an older host) draws the initial. */
  icon_hash?: string | null;
  /** Whose project this is, when the host only runs it (a copy made by
   *  `ensure_project`). Absent for a project the host owns. */
  home?: ProjectHome;
}

/** The device a project belongs to: the one it was added on, and the only one
 *  that edits it. */
export interface ProjectHome {
  /** The home's host id, the key a client that paired with it knows it by. */
  device: string;
  /** What the home called itself when this was written. */
  name: string;
}

/** A project as another device needs it to run one of its workspaces
 *  (`project_definition` on its home, `ensure_project` on the device that will
 *  run it). Small enough to keep, so a workspace can be started on a host
 *  while the home is out of reach. */
export interface ProjectDefinition {
  project_id: string;
  name: string;
  home: ProjectHome;
  /** In the project's own order; the first is its primary repository. */
  repos: RepoDefinition[];
}

export interface RepoDefinition {
  /** The repository's id on its home, kept by every copy. */
  id: string;
  /** The repository's folder name. */
  dir: string;
  /** Its `origin` URL, without credentials; null for a repository no other
   *  device can clone. */
  origin: string | null;
  label: string | null;
}

/** A project's stored icon (`project_icon_get`): a built-in glyph or an image's
 *  base64 bytes. Null from the op draws the initial. */
export type ProjectIconData = { glyph: string } | { mime: string; data: string };

/** One image a project's repositories offer as its icon
 *  (`project_icon_candidates`), best first. `path` is what `detected:` names. */
export interface ProjectIconCandidate {
  path: string;
  /** What found it ("Tauri app icon", "Favicon"). */
  source: string;
  width: number | null;
  mime: string;
  data: string | null;
}

export interface Workspace {
  /** Repos pinned in the sidebar. Empty on first launch. */
  repos: string[];
  /** Per-repo project metadata, parallel to `repos`. */
  projects: ProjectRef[];
  agents: AgentRecord[];
}

/** One auto-archive pass that moved something to History
 *  (`workspace:auto-archived`). `workspace:changed` already reloaded the
 *  sidebar; this names what went so the user can be told. */
export interface WorkspaceAutoArchivedEvent {
  agent_ids: string[];
  names: string[];
}

export interface ProjectDeleteResult {
  workspace: Workspace;
  deleted_agent_ids: string[];
  deleted_run_ids: string[];
}

/** Raw stream-json event from the agent's CLI. Shape varies by
 *  `type`; the UI pattern-matches. */
export interface AgentManagedEvent {
  agent_id: string;
  event: Record<string, unknown> & { type?: string };
  /** The agent's per-event count under the current host process, matching
   *  `LiveTurn.next_seq`: a client that replayed the running turn skips frames
   *  numbered below the snapshot it folded. Absent from hosts before it. */
  seq?: number;
}

export interface AgentStatusEvent {
  agent_id: string;
  status: AgentStatus;
  last_error: string | null;
  /** The kind of `last_error`, with an `error` status (see
   *  `AgentRecord.error_kind`). Absent from a host before it. */
  error_kind?: string | null;
  /** When the turn the agent owes its user began, epoch millis; null while it
   *  owes none. Absent from a host before it (see `helpers/turn`). */
  turn_since?: number | null;
}

/** Which step of a fresh spawn is running, from `agent:spawn-progress`. A host
 *  newer than this client can name a stage that is not here, so readers must
 *  tolerate an unknown value rather than index blindly. */
export type SpawnStage =
  | "preparing"
  | "cloning"
  | "indexing"
  | "attaching_repos"
  | "carrying"
  | "summarizing"
  | "starting";

/** Progress behind the `spawning` status — a label for the wait, never
 *  authoritative state. Not snapshotted: a client that connects mid-spawn has
 *  no stage until the next one fires. */
export interface AgentSpawnProgressEvent {
  agent_id: string;
  stage: SpawnStage;
  /** What the stage is working on, when it has something to name (the repo
   *  being checked out, say). */
  detail: string | null;
}

export interface AgentEffortEvent {
  agent_id: string;
  effort: string | null;
}

/** A folder on the user's machine granted to an agent (see
 *  `AgentRecord.folder_grants`). `path` is canonical once granted. */
export interface FolderGrant {
  path: string;
  writable: boolean;
}

/** What a grant or revoke left in place: the agent's grants, and whether the
 *  change still waits for the running turn to end before the agent relaunches
 *  with it (`applyAgentChangesNow` ends the turn early instead). */
export interface FolderGrantsUpdate {
  folder_grants: FolderGrant[];
  applies_at_turn_end: boolean;
}

/** What a grant left in place, and the folder it granted as the backend stored
 *  it: canonical (`~` expanded, links resolved), so it can differ from the path
 *  asked for — the one to name the folder by, in a message too. */
export interface FolderGranted extends FolderGrantsUpdate {
  granted: string;
}

/** `agent:folder-grants`: the agent's whole grant list after a change. */
export interface AgentFolderGrantsEvent extends FolderGrantsUpdate {
  agent_id: string;
}

export interface AgentModelEvent {
  agent_id: string;
  model: string | null;
}

export interface AgentTaskEvent {
  agent_id: string;
  task: string;
}

export interface AgentTitleEvent {
  agent_id: string;
  title: string;
}

/** The agent asked for the user's attention (its `notify` mailbox op): a
 *  headline and an optional body for a native notification. Nothing is
 *  stored; the turn's reply carries the substance. */
export interface AgentNotifyEvent {
  agent_id: string;
  title: string;
  body: string;
}

export interface AgentBranchEvent {
  agent_id: string;
  subdir: string;
  branch: string;
}

export interface AgentRepoAddedEvent {
  agent_id: string;
  repo: TrackedRepo;
}

/** A successful mutating git op (`commit`/`push`/`PR`/`update`) the agent ran
 *  this turn — the ground-truth signal that a delegated git action happened. */
export interface AgentGitActionEvent {
  agent_id: string;
  op: string;
}

export interface ShellOutputEvent {
  agent_id: string;
  /** Raw PTY bytes, base64-encoded over IPC. Decode with `decodeBase64`. */
  bytes: string;
}
