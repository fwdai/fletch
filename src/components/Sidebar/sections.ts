// A project group's workspaces by where their work stands. Pure: the rows and
// each one's `WorkState` in, the labelled sections and the rest out.

import type { AgentRecord } from "@/api";
import { WORK_STATES, type WorkState } from "@/workState";

/** The states a group lists under a label of their own: what the user may
 *  want to look at now. Everything else (shipped, idle) is the rest. */
const LABELLED: ReadonlySet<WorkState> = new Set<WorkState>(["needs-you", "working", "ready"]);

export interface AgentSection {
  state: WorkState;
  agents: AgentRecord[];
}

export interface SectionedAgents {
  /** The labelled sections with a row in them, in `WORK_STATES` order. */
  sections: AgentSection[];
  /** Every other row, under no label: what `foldAgents` folds. */
  rest: AgentRecord[];
}

/** The selected row, and the state it was last shown in. */
export interface HeldRow {
  agent: AgentRecord;
  state: WorkState;
}

/** Split a group's rows into the labelled sections and the rest. `states[i]`
 *  is where `agents[i]` stands.
 *
 *  Every list keeps the input order: a row's state decides which list it is
 *  in, never where it sits there.
 *
 *  The `held` row is placed by the state it was last shown in rather than its
 *  own, so the selected row stays put until the selection leaves it. Selecting
 *  a row is often what changes its state (it marks a finished turn seen), and
 *  a row that moved out from under the cursor would drop keyboard focus and
 *  make the next ↓ skip the rows it left behind. */
export function sectionAgents(
  agents: readonly AgentRecord[],
  states: readonly WorkState[],
  held?: HeldRow | null,
): SectionedAgents {
  const labelled = new Map<WorkState, AgentRecord[]>();
  const rest: AgentRecord[] = [];
  agents.forEach((a, i) => {
    const state = a === held?.agent ? held.state : states[i];
    const rows = labelled.get(state);
    if (!LABELLED.has(state)) rest.push(a);
    else if (rows) rows.push(a);
    else labelled.set(state, [a]);
  });
  const sections = WORK_STATES.flatMap((state) => {
    const rows = labelled.get(state);
    return rows ? [{ state, agents: rows }] : [];
  });
  return { sections, rest };
}
