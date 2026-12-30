import type { AgentRecord, AgentStatus } from "@/api";
import { needsSignIn } from "@/helpers/signIn";

/** The four glanceable states an agent's status collapses to (the status dot,
 *  the capsule's shimmer, the palette's label). Distinct from AgentStatus:
 *  `waiting` is derived (running + a pending question), and spawning/stopped
 *  fold into running/idle. */
export type DotStatus = "running" | "waiting" | "idle" | "error";

export const STATUS_LABEL: Record<DotStatus, string> = {
  running: "Working",
  waiting: "Waiting for input",
  idle: "Idle",
  error: "Failed",
};

/** Map the agent's run status (+ a pending question) to its glanceable state.
 *  `awaiting` mirrors the sidebar row: running with an unanswered prompt is
 *  "your court", not "still working". */
export function dotStatus(status: AgentStatus, awaiting: boolean): DotStatus {
  if (awaiting) return "waiting";
  if (status === "running" || status === "spawning") return "running";
  if (status === "error") return "error";
  return "idle";
}

/** [`dotStatus`] fed straight from store state: `pending` is the agent's
 *  `pendingToolUse` entry, and a question only counts as awaiting while the
 *  agent is actually working. An agent that needs a sign-in is waiting on
 *  its user too, not failed (`needsSignIn`). */
export function agentDotStatus(
  agent: Pick<AgentRecord, "status" | "error_kind">,
  pending: Record<string, string> | undefined,
): DotStatus {
  const { status } = agent;
  const working = status === "running" || status === "spawning";
  const asked = working && Object.keys(pending ?? {}).length > 0;
  return dotStatus(status, asked || needsSignIn(agent));
}
