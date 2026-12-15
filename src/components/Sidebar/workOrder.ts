// A project group's workspaces in the order their work calls for. Pure: the
// rows and each one's `WorkState` in, the rows that lead the group and the rest
// out.

import type { AgentRecord } from "@/api";
import { WORK_STATES, type WorkState } from "@/workState";

/** The states that lead a group: what the user may want to look at now.
 *  Everything else (shipped, idle) is the rest. */
const FRONT: ReadonlySet<WorkState> = new Set<WorkState>(["needs-you", "ready", "working"]);

export interface WorkOrder {
  /** The rows in a `FRONT` state, by state in `WORK_STATES` order. */
  front: AgentRecord[];
  /** Every other row: what `foldAgents` folds. */
  rest: AgentRecord[];
}

/** The selected row, and the state it was last shown in. */
export interface HeldRow {
  agent: AgentRecord;
  state: WorkState;
}

/** Order a group's rows by where their work stands. `states[i]` is where
 *  `agents[i]` stands.
 *
 *  Rows of one state keep the input order, and so does the rest: a row's state
 *  decides which run of rows it is in, never where it sits there.
 *
 *  The `held` row is placed by the state it was last shown in rather than its
 *  own, so the selected row stays in its group until the selection leaves it
 *  (rows around it still move as their own states change). Selecting
 *  a row is often what changes its state (it marks a finished turn seen), and
 *  a row that moved out from under the cursor would drop keyboard focus and
 *  make the next ↓ skip the rows it left behind. */
export function orderByWork(
  agents: readonly AgentRecord[],
  states: readonly WorkState[],
  held?: HeldRow | null,
): WorkOrder {
  const byState = new Map<WorkState, AgentRecord[]>();
  const rest: AgentRecord[] = [];
  agents.forEach((a, i) => {
    const state = a === held?.agent ? held.state : states[i];
    const rows = byState.get(state);
    if (!FRONT.has(state)) rest.push(a);
    else if (rows) rows.push(a);
    else byState.set(state, [a]);
  });
  const front = WORK_STATES.flatMap((state) => byState.get(state) ?? []);
  return { front, rest };
}
