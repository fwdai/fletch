import { perHost } from "./perHost";

/** Each host's agents the user stopped, whose dying process may still flush a
 *  turn_end: that one must not chime as a completion. */
export const interruptedAgents = perHost(() => new Set<string>());

/** What an agent's current turn has already told its user: that it failed,
 *  or the more specific ask to sign in. */
export type Told = "failure" | "sign-in";

/** Each host's agents whose current turn already told its user something
 *  (`shouldTell`). Cleared on `running` and `spawning`, the start of a new
 *  turn or spawn attempt. */
export const toldAgents = perHost(() => new Map<string, Told>());

/** Whether to tell the user `what` about `agentId` now, noting that it was.
 *  One failure can arrive twice (a failed turn_end, then the process exiting
 *  into `error` status), so whichever lands first is told and the other is
 *  skipped. The ask to sign in is told even after a failure was: a login the
 *  API refused ends the turn as failed before the host says a sign-in is
 *  owed, and the ask is the part the user can act on. A failure after the
 *  ask adds nothing. */
export function shouldTell(told: Map<string, Told>, agentId: string, what: Told): boolean {
  const before = told.get(agentId);
  if (before === what || before === "sign-in") return false;
  told.set(agentId, what);
  return true;
}
