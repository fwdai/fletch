// When the agent finishes a turn, the project's app is started so its result
// is there to look at (the Preview panel) without anyone pressing Start.
//
// Only for the workspace in front of the user: every finished turn of a fleet
// starting a dev server would be heavy, and nobody is looking at the others.
// And never against the user: an app they stopped stays stopped until they
// start it again.
//
// Whether the project has anything to run is not decided here. The host knows
// the command in effect, and answers a start it is told came from a finished
// turn by doing nothing when there is none (`RunTrigger::TurnEnded`). Nor is
// whether the turn changed anything: what this client holds of the checkout
// is a poll behind, and the app is worth having up either way.
import { type EnvironmentId, environmentEntry } from "./environments";
import { gateReason } from "./gates";
import { surfaceAgent } from "./surface";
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
 *  the project's app. */
export function shouldStartPreview(
  state: AppState,
  hostId: EnvironmentId,
  agentId: string,
): boolean {
  if (!state.features.preview) return false;
  // A host that cannot run the project's scripts has no Preview tab either.
  if (gateReason(environmentEntry(hostId), "runScripts")) return false;
  // The agent in front of the user, on the host on screen: not one whose
  // selection a roadmap or a settings screen is covering, and not a chat with
  // a purpose of its own (the project manager's), which builds nothing.
  if (state.activeEnvironmentId !== hostId) return false;
  const agent = surfaceAgent(state);
  if (agent?.id !== agentId || agent.purpose || agent.archive) return false;
  const phase = state.runs[agentId]?.phase ?? "idle";
  if (phase === "setup" || phase === "running") return false;
  return !stoppedByUser.has(keyOf(hostId, agentId));
}
