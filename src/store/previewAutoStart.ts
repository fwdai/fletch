// When the agent finishes a turn, the project's app is started so its result
// is there to look at (the Preview panel) without anyone pressing Start.
//
// Only for the workspace on screen: every finished turn of a fleet starting a
// dev server would be heavy, and nobody is looking at the others. Only when
// there is work to show. And never against the user: an app they stopped
// stays stopped until they start it again.
import { agentRecord } from "@/helpers/agentLookups";
import { type EnvironmentId, environmentEntry } from "./environments";
import { gateReason } from "./gates";
import type { AppState } from "./types";

/** Runs the user stopped by hand, as `${hostId}:${agentId}`. In memory: a
 *  choice about the session's app, not a setting. */
const stoppedByUser = new Set<string>();
const keyOf = (hostId: EnvironmentId, agentId: string) => `${hostId}:${agentId}`;

/** The user pressed Stop (`stopped`) or Start in the Preview panel. */
export function noteRunByUser(hostId: EnvironmentId, agentId: string, stopped: boolean): void {
  if (stopped) stoppedByUser.add(keyOf(hostId, agentId));
  else stoppedByUser.delete(keyOf(hostId, agentId));
}

/** Whether the turn that just ended for `agentId` on `hostId` should start
 *  the project's app. The host answers a start with nothing to run, or one
 *  already running, by doing nothing, so this only has to rule out the cases
 *  where starting would be wrong rather than pointless. */
export function shouldStartPreview(
  state: AppState,
  hostId: EnvironmentId,
  agentId: string,
): boolean {
  if (!state.features.preview) return false;
  // A host that cannot run the project's scripts has no Preview tab either.
  if (gateReason(environmentEntry(hostId), "runScripts")) return false;
  if (state.activeEnvironmentId !== hostId || state.selectedAgentId !== agentId) return false;
  // A chat with a purpose of its own (the project manager's) builds nothing.
  const agent = agentRecord(state, agentId);
  if (!agent || agent.purpose || agent.archive) return false;
  const phase = state.runs[agentId]?.phase ?? "idle";
  if (phase === "setup" || phase === "running") return false;
  if (stoppedByUser.has(keyOf(hostId, agentId))) return false;
  // Something to show: changes in the tree, or commits of its own.
  const changed = (state.gitShortstats[agentId]?.file_count ?? 0) > 0;
  const ahead = (state.gitStates[agentId]?.ahead ?? 0) > 0;
  return changed || ahead;
}
