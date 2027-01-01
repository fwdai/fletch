// The gate table and the pure predicates over it, with the two other refusals a
// host's controls show (a provider it cannot run, a connection that is down).
// Split from `capabilities.ts` so store slices can apply them without importing
// the store: this module imports no store, only the environment entry type and
// the op check.
//
// A paired host answers a subset of this app's commands — the rows of
// docs/remote-protocol.md's op table — so a control whose op is not on it has
// to say so rather than fail on click. Gating is by op NAME, never by version
// (docs/multi-host-plan.md §5.1): `hostSupports` takes a host that reported a
// `protocol` at its word, and reads a host that reported none as the v2 default
// set, which is today's phone surface.
//
// The local environment is never gated. That is the whole rule for it: with no
// paired hosts every gate below answers `null` and the app is what it was.

import { type HostProvider, hostHasFeature, hostSupports } from "@/remote/types";
import type { EnvironmentEntry } from "./environments";

/** One thing the UI offers, and why a remote host may not be able to.
 *
 *  `op` is what the control would call: one op, or every op the flow needs from
 *  end to end — a host that answers some of them would otherwise be offered a
 *  control that fails halfway through. */
interface Gate {
  op: string | readonly string[];
  /** A named behaviour the flow needs beside its ops (`protocol.features`):
   *  for what a host that already answers the op may still not do. */
  feature?: string;
  /** The feature itself, in two or three words — what a list of what this host
   *  cannot do reads as. The `reason` is the sentence; this is the name. */
  label: string;
  reason: string;
}

/** Every gate in the app, so the reasons are written once and read the same
 *  way everywhere. Keep the wording short: it is a tooltip, not a dialog. */
export const GATES = {
  /** Pinning a folder that is already on the host. Every remote route into it
   *  browses the disk first — the native picker cannot see it — so the flow is
   *  `list_dir` then `add_workspace_repo`, and a host answering only one of them
   *  would be offered a picker with nowhere to send the folder. Both have been
   *  on the wire since v2, so this closes only against a narrower host. */
  openProject: {
    op: ["list_dir", "add_workspace_repo"],
    label: "Adding projects",
    reason: "This host is too old to add a project — add it on the host.",
  },
  /** Cloning from GitHub: the same browse for the destination, the clone
   *  itself, and the two `gh_*` reads the repo list and the connect prompt are
   *  built on. */
  cloneProject: {
    op: ["list_dir", "clone_repo", "gh_status", "gh_repo_list"],
    label: "Cloning a repository",
    reason: "This host is too old to clone a repository — clone it on the host.",
  },
  /** Creating a fresh repo: browse for the parent, then create it there.
   *  `create_repo` went on the wire with the project-settings family, so this
   *  closes only against a host from before them. */
  createProject: {
    op: ["list_dir", "create_repo"],
    label: "Creating a project",
    reason: "This host can't create a repository from here yet.",
  },
  /** The project settings page's writes, as one gate: the display name, the
   *  repo list (attach, detach, relocate, label, unpin) and deleting the
   *  project. Every op the page can call, so a host that answers only some of
   *  them is not offered a page whose other half fails on click — they went on
   *  the wire together, so in practice a host has all of them or none.
   *  `list_dir` is in the list for attach and relocate, which browse the host's
   *  disk for the folder first. */
  projectAdmin: {
    op: [
      "list_dir",
      "rename_project",
      "delete_project",
      "project_has_running_agents",
      "attach_repo_to_project",
      "detach_repo_from_project",
      "relocate_repo",
      "set_repo_label",
      "remove_workspace_repo",
    ],
    label: "Project settings",
    reason: "This host is too old to change project settings — change them on the host.",
  },
  /** The host's own configuration in Settings: the alerts, the idle sweep,
   *  code indexing, the sandbox engine and its launch knobs
   *  (docs/remote-protocol.md, "Settings"). The read and every setter, which
   *  went on the wire together under the `projects` scope. */
  hostSettings: {
    op: [
      "get_settings",
      "set_notify_turn_complete",
      "set_notify_pr_activity",
      "set_auto_archive_idle_days",
      "set_code_indexing_enabled",
    ],
    label: "Host settings",
    reason: "This host is too old to change its settings from here. Change them on the host.",
  },
  /** A provider's binary override in Settings. Its own gate because it is
   *  `publish`-scoped: it chooses a program the host runs as the user, so a
   *  device paired without full access keeps the rest of the host's settings
   *  but may not set it, and the reason names both causes. */
  agentBinary: {
    op: ["get_settings", "set_agent_bin_override"],
    label: "Agent binary",
    reason:
      "This host is too old, or this device isn't paired with full access. Change the agent's path on the host.",
  },
  /** Settings › Git's publishing preferences and attribution. Their own gate
   *  because they are `publish`-scoped: a device paired without it reads them
   *  but may not change them, so the reason names both causes. */
  publishSettings: {
    op: [
      "get_settings",
      "set_publish_confirmation",
      "set_publish_approval_wait",
      "set_branch_prefix",
      "set_draft_prs",
      "set_agent_attribution_removed",
    ],
    label: "Publishing settings",
    reason:
      "This host is too old, or this device isn't paired to publish. Change publishing settings on the host.",
  },
  /** A project page's run commands, env sharing, Linear team, roadmap
   *  autonomy and turn-end verify — every `project_settings` row the host
   *  reads, through one allowlisted pair. */
  projectSettings: {
    op: ["get_project_settings", "set_project_setting"],
    label: "Project preferences",
    reason: "This host is too old to change this project's settings — change them on the host.",
  },
  /** A project's `.fletch/settings.json`: what it says, and approving the hosts
   *  it adds for the project's boxes. */
  projectFile: {
    op: ["project_file_status", "project_file_approve"],
    label: "Project settings file",
    reason:
      "This host is too old to read this project's .fletch/settings.json — review it on the host.",
  },
  /** Changing a project's settings file from the app. */
  projectFileEdit: {
    op: "project_file_edit",
    label: "Editing the settings file",
    reason:
      "This host is too old to edit this project's .fletch/settings.json from here — edit the file on the host.",
  },
  /** The egress allow-list layer by layer, and the user's global list. */
  egressPolicy: {
    op: ["box_egress_overview", "set_box_egress_global"],
    label: "Box network allow-list",
    reason: "This host is too old to show or change what VMs may reach. Change it on the host.",
  },
  /** The network posture (Open, Ask me, Allow list) and the prompt that the
   *  `ask` posture raises: a host from before them holds nothing and prompts
   *  nobody, so the picker and the answers hide, and the lists stay. */
  egressPrompt: {
    op: ["set_box_setting", "box_egress_pending", "box_egress_answer"],
    label: "Network posture",
    reason: "This host is too old to ask before a VM reaches a new host. Update it.",
  },
  /** What VMs reached lately, from the host's log. */
  egressActivity: {
    op: "box_egress_activity",
    label: "Network activity",
    reason: "This host is too old to record what its VMs reach. Update it.",
  },
  /** Opening a VM's network for one turn. */
  egressTurn: {
    op: "box_egress_open_turn",
    label: "Opening the network for a turn",
    reason: "This host is too old to open a VM's network for a turn. Update it.",
  },
  /** Stopping a VM. Its own gate because it needs the `agents` scope where
   *  reading the list needs only `observe`, so a device can see a VM it may not
   *  stop. */
  stopVm: {
    op: "box_stop",
    label: "Stopping a VM",
    reason: "This device can't stop VMs on this host.",
  },
  /** Downloading the VM image and retrying its tools. Reading where setup
   *  stands needs only `observe`; acting on it needs `projects`. */
  vmSetup: {
    op: ["box_image_install", "box_image_cancel", "box_tools_retry"],
    label: "VM setup",
    reason: "This device can't change VM setup on this host.",
  },
  /** The Workspace VMs list on Settings › Sandbox. */
  vmList: {
    op: "box_list",
    label: "The VM list",
    reason: "This host is too old to list its VMs. Update it.",
  },
  sideShell: {
    op: "open_agent_shell",
    label: "Terminals",
    reason: "Terminals aren't available on a remote host yet.",
  },
  runScripts: {
    op: "run_start",
    label: "Running the app",
    reason: "Running the app isn't available on a remote host yet.",
  },
  workflows: {
    op: "wf_list_runs",
    label: "Workflows",
    reason: "This host is too old to run workflows.",
  },
  roadmap: {
    op: "roadmap_create_item",
    label: "The roadmap",
    reason: "This host is too old to drive a roadmap board.",
  },
  /** Capturing a line into the roadmap's inbox. Its own gate: a host from
   *  before the inbox drives a board but has no `captured` row to land it in. */
  roadmapCapture: {
    op: "roadmap_capture",
    label: "Capturing to the roadmap",
    reason: "This host is too old to capture into the roadmap inbox — update it.",
  },
  /** Autopilot's switches — the project's and the per-agent pause. The loop
   *  runs on the host, so a host from before `autopilot_set` has none to flip,
   *  and a device paired without `publish` may not (an enrolled checkout's
   *  pushes skip the prompt). */
  autopilot: {
    op: "autopilot_set",
    label: "Autopilot",
    reason: "This host is too old to run autopilot — update it.",
  },
  /** The local reviewer: a hidden agent the host runs over a checkout. The
   *  turn, its verdict and the threads it raises all live on the host, so a
   *  host from before `review_start` has no reviewer to run. */
  review: {
    op: "review_start",
    label: "Local review",
    reason: "This host is too old to run a local reviewer. Update it.",
  },
  /** The host's built-in reviewer: a review with no custom agent set up. A
   *  host from before it answers `review_start` and refuses it until a custom
   *  reviewer exists in its own library, which this app neither sees nor
   *  writes. So no control closes on this gate: the start is offered, and
   *  this reason is what a refusal reads as (`reviewStartError`). */
  reviewBuiltIn: {
    op: "review_start",
    feature: "review_built_in",
    label: "Built-in reviewer",
    reason:
      "This host reviews only with a custom agent set up on it. Update the host, or add a Reviewer agent there.",
  },
  fork: {
    op: "fork_agent",
    label: "Forking",
    reason: "Forking isn't available on a remote host yet.",
  },
  /** Rewinding a session in place: the rewind, the preview its menu and
   *  confirmation read, and the undo offered after a code restore (asked
   *  about, used or discarded). Not on the wire yet, like forking. */
  rewind: {
    op: [
      "rewind_agent",
      "preview_rewind_code",
      "undo_code_restore",
      "discard_code_undo",
      "has_code_undo",
    ],
    label: "Rewinding",
    reason: "Rewinding isn't available on a remote host yet.",
  },
  /** Moving a workspace between the Linux VM and the macOS sandbox. Not on
   *  the wire yet, like rewinding. */
  moveSandbox: {
    op: "move_workspace",
    label: "Moving a workspace",
    reason: "Moving a workspace isn't available on a remote host yet.",
  },
  /** Moving an agent onto another provider account. The picker lists the
   *  host's accounts, so the gate stays closed until the list is on the wire
   *  too; otherwise a remote agent would be offered this Mac's accounts. */
  switchAccount: {
    op: ["list_provider_accounts", "switch_agent_account"],
    label: "Switching accounts",
    reason: "Switching accounts isn't available on a remote host yet.",
  },
  /** Merging a PR is on the wire, so this closes only against a host from
   *  before the op existed — the same shape as any other added op. */
  mergePr: {
    op: "merge_pr",
    label: "Merging a PR",
    reason: "This host is too old to merge a PR — merge it on GitHub.",
  },
  /** Switching which of a checkout's PRs the Git panel follows. A local write on
   *  the host (no GitHub call), so it closes only against a host from before
   *  checkouts held a set of PRs. */
  focusPr: {
    op: "set_focused_pr",
    label: "Switching PRs",
    reason: "This host is too old to switch between PRs — update it.",
  },
  /** Checking out a PR's branch in the checkout and focusing it. Acts inside
   *  the checkout, like the working-tree moves, so it closes only against a
   *  host from before the op existed. */
  checkoutPr: {
    op: "checkout_pr",
    label: "Switching branches",
    reason: "This host is too old to switch branches — ask the agent to check it out.",
  },
  /** Bringing an archived session back. Also only closed by an older host. */
  restore: {
    op: "restore_agent",
    label: "Restoring a session",
    reason: "This host is too old to restore an archived session.",
  },
  /** The Git panel's working-tree actions. All five are on the wire — they act
   *  inside the agent's checkout, the reach `commit_agent` has — so these close
   *  only against a host from before the ops existed. */
  pull: {
    op: "pull_agent",
    label: "Pulling",
    reason: "This host is too old to pull — pull on the host.",
  },
  rebase: {
    op: "rebase_agent",
    label: "Rebasing",
    reason: "This host is too old to rebase — rebase on the host.",
  },
  stash: {
    op: "stash_agent",
    label: "Stashing",
    reason: "This host is too old to stash — stash on the host.",
  },
  discardChanges: {
    op: "discard_agent_changes",
    label: "Discarding changes",
    reason: "This host is too old to discard changes — discard on the host.",
  },
  abortMerge: {
    op: "abort_merge_agent",
    label: "Aborting a merge",
    reason: "This host is too old to abort the merge — abort on the host.",
  },
  /** Clearing the config keys a refused checkout names. Writes only the
   *  checkout's own `.git/config`, so it is on the wire like the five above. */
  clearCheckoutConfig: {
    op: "clear_checkout_config",
    label: "Removing blocking git settings",
    reason: "This host is too old to remove these settings — remove them on the host.",
  },
  /** Handing a git playbook to the agent. The host owns the delegation —
   *  holding the trigger while the agent is mid-turn, deciding when it is done —
   *  so a host from before `delegate_git` cannot run one, and a device paired
   *  without `publish` may not (a delegation's own pushes skip the prompt). */
  delegateGit: {
    op: "delegate_git",
    label: "Agent git actions",
    reason: "This host can't hand git actions to the agent — update it, or ask in the chat.",
  },
  /** The one Git-panel action deliberately withheld rather than pending: it
   *  runs `git branch -D` in the user's real clone, outside every checkout
   *  (docs/remote-protocol.md, "Withheld on policy"). No host advertises the
   *  op, so this closes on every remote environment — and opens by itself if a
   *  later release does add the row. */
  deleteBranch: {
    op: "delete_branch_agent",
    label: "Deleting a branch",
    reason: "Delete the branch on the host — it lives in the project repo, not the session.",
  },
  /** Running a workspace of a project that belongs to another device: the host
   *  clones the project from its remotes, then spawns there
   *  (docs/remote-protocol.md, "Projects on another device"). Closes only
   *  against a host from before copies. */
  projectCopy: {
    op: "ensure_project",
    label: "Running projects from other devices",
    reason: "This host is too old to run a project from another device. Update it.",
  },
  /** Choosing a project's icon: the scan's candidates and the choice. Drawing
   *  one needs no gate — a host sends an `icon_hash` only if it can answer. */
  projectIcon: {
    op: ["project_icon_candidates", "project_icon_set"],
    label: "Project icon",
    reason: "This host is too old to change the project's icon — update it.",
  },
} as const satisfies Record<string, Gate>;

export type GateName = keyof typeof GATES;

/** The flows behind "Add project". The popover is offered while the environment
 *  can run any of them — each row inside says for itself whether it can — and
 *  refused, wherever it is asked for, when it can run none. */
export const ADD_PROJECT_GATES = ["openProject", "cloneProject", "createProject"] as const;

/** The ops `gate` needs a host to answer. Written as a bare string for the
 *  common one-op case, so this is where the two shapes become one. */
export function requiredOps(gate: GateName): readonly string[] {
  const { op } = GATES[gate];
  return typeof op === "string" ? [op] : op;
}

/** Why `gate` is closed in `env`, or null when it is open. Pure, so the gate
 *  table is testable without a store or a host.
 *
 *  Every op the flow needs, not just its last one: a host that takes the folder
 *  but cannot list a directory would otherwise be offered a picker that opens
 *  on an error. */
export function gateReason(env: EnvironmentEntry, gate: GateName): string | null {
  if (env.kind === "local") return null;
  const { feature, reason }: Gate = GATES[gate];
  const answers = requiredOps(gate).every((op) => hostSupports(env.protocol, op));
  const behaves = feature === undefined || hostHasFeature(env.protocol, feature);
  return answers && behaves ? null : reason;
}

/** Why none of `gates` can run in `env`, or null while at least one of them
 *  can. For a control that is a way in to several flows — the sidebar's "+",
 *  which opens a menu of three — since disabling it on one flow's gate would
 *  hide the others behind it. The reason given is the first gate's, the one the
 *  control is named after. */
export function anyGateReason(env: EnvironmentEntry, gates: readonly GateName[]): string | null {
  let first: string | null = null;
  for (const gate of gates) {
    const reason = gateReason(env, gate);
    if (reason === null) return null;
    first ??= reason;
  }
  return first;
}

/** A gate that is closed in one environment: the feature's name and the reason
 *  its control gives, carried together so a list of them can be both counted
 *  and read out. */
export interface ClosedGate {
  name: GateName;
  label: string;
  reason: string;
}

/** Every gate closed in `env`, in table order. Empty for the local environment
 *  and for a host that answers everything this app asks of it.
 *
 *  Membership in `protocol.ops` and `protocol.features`, never a version
 *  comparison — `gateReason` is
 *  the only judge here, so the list and the controls themselves can never
 *  disagree (src/remote/types.ts, `hostSupports`). */
export function closedGates(env: EnvironmentEntry): ClosedGate[] {
  return (Object.keys(GATES) as GateName[]).flatMap((name) => {
    const reason = gateReason(env, name);
    return reason ? [{ name, label: GATES[name].label, reason }] : [];
  });
}

// ── Which providers a host can run ──────────────────────────────────────────
//
// A gate above is about an *op* a host may not answer; this is about a provider
// CLI a host may not have. Same shape of answer — a string a control shows
// instead of working, or null — and the same rule for the local environment:
// This Mac's providers are probed by this Mac (src/store/providers.ts) and
// nothing here touches them.

/** How the operator fixes a signed-out provider, on the host. The desktop
 *  cannot: installing and signing in are never on the wire, so the client
 *  quotes the command rather than offering a button (docs/remote-protocol.md,
 *  "Which providers a host can run"). */
export const fixFor = (p: HostProvider): string =>
  p.loginCommand
    ? `run \`fletch-host provider login ${p.id}\` there`
    : // antigravity and pi have no login command: their credential is made
      // elsewhere and only lands on the host, so pointing at `provider login`
      // would be a dead end.
      "sign it in there; its CLI has no login command";

/** How `providerId` is signed in on `env`, a paired host, as a sentence. For
 *  a notice about an agent the host itself could not sign in: said even when
 *  the host's last `host_providers` answer reads otherwise or lists nothing,
 *  since that answer is from the handshake and the failure is from now.
 *
 *  `accountId` is a managed account, when the notice is about one. Those are
 *  made and signed in under Settings › Providers of the Fletch that runs the
 *  host; `fletch-host provider login` signs in the provider's own default
 *  login and would leave the account as it is. */
export function hostSignInFix(
  env: EnvironmentEntry,
  providerId: string,
  accountId?: string,
): string {
  if (accountId) {
    return `On ${env.name}: sign the account ${accountId} in under Settings › Providers there.`;
  }
  const row = env.providers?.find((p) => p.id === providerId);
  return `On ${env.name}: ${row ? fixFor(row) : "sign it in there"}.`;
}

/** Why `providerId` can't be spawned in `env`, or null when it can.
 *
 *  Null is also the answer whenever the client does not *know*: the local
 *  environment, a host too old to answer `host_providers`, a host not greeted
 *  yet, a provider the host did not list, and an `unknown` login probe. A
 *  client that knows nothing blocks nothing — the spawn behaves exactly as it
 *  did before this op existed. */
export function providerReason(env: EnvironmentEntry, providerId: string): string | null {
  if (env.kind === "local") return null;
  const row = env.providers?.find((p) => p.id === providerId);
  if (!row) return null;
  if (!row.installed) return `Not installed on ${env.name}`;
  // `unknown` is a probe that could not tell, not a claim that it is signed
  // out; blocking on it would send the user after a login they already have.
  if (row.auth !== "signed_out") return null;
  return `Not signed in on ${env.name} — ${fixFor(row)}`;
}

/** How an environment's connection is doing, in words. Here beside the gate
 *  reasons because it is the same kind of thing — the short sentence a surface
 *  shows instead of the control it can't offer — and because several surfaces
 *  say it (a host's chip, Settings' host picker, the main pane while a host
 *  has nothing to show, and the run-target picker's hosts).
 *
 *  `retrying` is what separates a host that will come back on its own from one
 *  only the user can fix: the client schedules no retry behind "this device is
 *  not paired any more". */
export function connectionLabel(env: EnvironmentEntry): string {
  if (env.kind === "local") return "this machine";
  switch (env.connection) {
    case "connected":
      return "connected";
    case "connecting":
      return "connecting…";
    default:
      return env.retrying ? "reconnecting…" : (env.error ?? "offline");
  }
}
