// builders.ts — items the queue is building with an ordinary agent.
//
// An item no workflow is named for is built by an ordinary agent: the drainer
// leaves it `active` with `agent_id` set and no `run_id` (see
// roadmap/agent_build.rs; the manual hand-off stamps `agent_id` only on
// `proposed | open`). Pure, so the selectors that read it stay store-free;
// `useBuilders` is what reads the agents' state out of the store.

import type { RoadmapItem } from "@/api";

/** The agent the queue is building `item` with, or null when it isn't. */
export function buildingAgent(item: RoadmapItem): string | null {
  return item.status === "active" && item.agent_id && !item.run_id ? item.agent_id : null;
}

/** Where a building agent stands:
 *  - `working` — mid-turn and not paused on a question;
 *  - `waiting` — its turn is over, or it paused on a question: the user's move;
 *  - `pr` — a PR is bound to one of its checkouts, so the queue is about to move
 *    the item to review. */
export type BuilderState = "working" | "waiting" | "pr";

export interface Builder {
  state: BuilderState;
  /** When the agent was spawned (ms epoch) — the build's start. */
  startedAt?: number;
}
