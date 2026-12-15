// workState.ts — where a unit of work stands, in the one vocabulary every
// surface uses for it: the sidebar's groups, the workspace's own state line,
// Home's list of what is waiting.
//
// A unit of work is a workspace: an agent taking something from its brief to a
// landed pull request, whether the brief is a roadmap item or a prompt. The
// states answer the only question the user has about it at a glance — is it
// mine to act on — rather than what the process is doing:
//
//   needs-you — it stopped and cannot continue without the user: it asked a
//               question, it failed, it finished a turn nobody has read, or
//               the queue is building an item with it and it ended its turn
//               without a pull request.
//   working   — mid-turn.
//   ready     — its pull request is open: the work is there to check and merge.
//   shipped   — its pull request merged.
//   idle      — none of the above: read, and nothing open.
//
// The rule is pure (`workState`); `agentWorkState` reads its inputs out of the
// store the way the sidebar row and the chat do, so no surface can disagree
// with another about a workspace.

import type { AgentRecord, PrStatus } from "@/api";
import { agentRecord, isAgentBusy } from "@/helpers";
import { type AppState, useAppStore } from "@/store";
import { prSnapshot } from "@/util/prState";

export type WorkState = "needs-you" | "working" | "ready" | "shipped" | "idle";

/** The states in the order a list shows them: what is the user's first, and a
 *  pull request to check is the user's move as much as a question is. */
export const WORK_STATES: readonly WorkState[] = [
  "needs-you",
  "ready",
  "working",
  "shipped",
  "idle",
];

export const WORK_STATE_LABEL: Record<WorkState, string> = {
  "needs-you": "Needs you",
  working: "Working",
  ready: "Ready to check",
  shipped: "Shipped",
  idle: "Idle",
};

export interface WorkInput {
  /** A turn is in flight (`isAgentBusy`). */
  busy: boolean;
  /** Paused on a question or a plan it wants approved. */
  asking: boolean;
  /** Its process exited with an error. */
  failed: boolean;
  /** A turn ended while the workspace was not open (`unseenResults`). */
  unseen: boolean;
  /** The queue is building a roadmap item with it (`buildingAgent`): a turn
   *  that ends without a pull request leaves the item waiting on the user. */
  building: boolean;
  /** The primary checkout's pull request, or null with none bound. */
  pr: PrStatus | null;
}

export function workState(w: WorkInput): WorkState {
  // A question outranks the turn it interrupts: the status stays busy while
  // the agent waits on an answer.
  if (w.asking || w.failed) return "needs-you";
  if (w.busy) return "working";
  if (w.pr === "open") return "ready";
  if (w.pr === "merged") return "shipped";
  return w.unseen || w.building ? "needs-you" : "idle";
}

/** [`workState`] for a live agent, read from the store. `building` is the one
 *  input the store does not hold: whether a roadmap item names this agent as
 *  its builder.
 *
 *  Every input is the store's current word: the record is looked up again
 *  rather than trusted from the caller, who may hold an older one, and a live
 *  pull-request state wins even when it is `null` — the host's confirmation
 *  that there is none — so the record's snapshot fills in only for a checkout
 *  never read. */
export function agentWorkState(s: AppState, agent: AgentRecord, building = false): WorkState {
  const current = agentRecord(s, agent.id) ?? agent;
  const live = s.prStates[agent.id];
  const pr = live !== undefined ? live : prSnapshot(current.repos[0]);
  return workState({
    busy: isAgentBusy(s, agent.id, current.status),
    asking: Object.keys(s.pendingToolUse[agent.id] ?? {}).length > 0,
    failed: current.status === "error",
    unseen: s.unseenResults[agent.id] === true,
    building,
    pr: pr?.state ?? null,
  });
}

/** [`agentWorkState`] as a subscription. */
export function useWorkState(agent: AgentRecord, building = false): WorkState {
  return useAppStore((s) => agentWorkState(s, agent, building));
}
