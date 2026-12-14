// useBuilders.ts — what the agents building the board's items are doing, read
// from the signals every other surface reads: `isAgentBusy`, the sidebar's
// pending question, and the primary checkout's bound PR. So the board can never
// disagree with the sidebar about an agent.

import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import type { RoadmapItem } from "@/api";
import { agentRecord, isAgentBusy } from "@/helpers";
import { type AppState, useAppStore } from "@/store";
import { type Builder, type BuilderState, buildingAgent } from "./builders";

/** A live agent's state, or null when the store holds no live record of it. */
export function builderState(s: AppState, agentId: string): BuilderState | null {
  const agent = agentRecord(s, agentId);
  if (!agent || agent.archive) return null;
  // The item's PR is the primary checkout's, as the engine binds it: one in
  // another of the project's repos leaves the build unsettled.
  if (agent.repos[0]?.pr_number != null) return "pr";
  // The sidebar's `awaiting`: a pending question leaves the status `running`.
  const asking = Object.keys(s.pendingToolUse[agentId] ?? {}).length > 0;
  return isAgentBusy(s, agentId, agent.status) && !asking ? "working" : "waiting";
}

/** The board's building agents, by agent id. One the store holds no live record
 *  of is absent — the drainer settles its item on its next tick. */
export function useBuilders(items: readonly RoadmapItem[]): ReadonlyMap<string, Builder> {
  const ids = useMemo(
    () => items.map(buildingAgent).filter((id): id is string => id !== null),
    [items],
  );
  const states = useAppStore(useShallow((s) => ids.map((id) => builderState(s, id))));
  const createdAt = useAppStore(useShallow((s) => ids.map((id) => agentRecord(s, id)?.created_at)));
  return useMemo(() => {
    const out = new Map<string, Builder>();
    ids.forEach((id, i) => {
      const state = states[i];
      if (!state) return;
      const at = Date.parse(createdAt[i] ?? "");
      out.set(id, { state, startedAt: Number.isNaN(at) ? undefined : at });
    });
    return out;
  }, [ids, states, createdAt]);
}
