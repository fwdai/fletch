import { useEffect, useMemo, useRef } from "react";
import type { AgentRecord, RoadmapItem } from "@/api";
import { buildingAgent } from "@/components/RoadmapScreen/Roadmap/builders";
import { useAcrossHosts } from "@/store";
import type { EnvironmentId } from "@/store/environments";
import { agentWorkState, type WorkState } from "@/workState";
import { orderByWork, type WorkOrder } from "./workOrder";

interface Options {
  /** The host each row runs on, whose store its state is read from. */
  hostOf: (a: AgentRecord) => EnvironmentId;
  /** The roadmap item the row's agent is stamped on, where the group reads
   *  that board: an item the queue is building with it. */
  itemOf: (a: AgentRecord) => RoadmapItem | undefined;
  /** The selected row, when it is one of `agents`. */
  selected: AgentRecord | undefined;
}

export interface GroupWork extends WorkOrder {
  /** Where each row stands now, for its glyph. The held row's own state, not
   *  the one it is placed by. */
  stateOf: (a: AgentRecord) => WorkState;
}

/** A group's rows in the order their work calls for (`orderByWork`), from one
 *  subscription for the group, each row read on the host it runs on. The
 *  selected row is held where it was last shown. */
export function useWorkOrder(
  agents: readonly AgentRecord[],
  { hostOf, itemOf, selected }: Options,
): GroupWork {
  const states = useAcrossHosts((view) =>
    agents.map((a) => {
      const item = itemOf(a);
      const building = item !== undefined && buildingAgent(item) === a.id;
      return agentWorkState(view(hostOf(a)), a, building);
    }),
  );
  // The state each row was last placed by, by host and id: a record is
  // replaced with every snapshot, and ids repeat across hosts.
  const placed = useRef<ReadonlyMap<string, WorkState>>(new Map());
  const keyOf = (a: AgentRecord) => `${hostOf(a)}:${a.id}`;
  const held = selected && placed.current.get(keyOf(selected));
  const work = useMemo(() => {
    const order = orderByWork(
      agents,
      states,
      selected && held ? { agent: selected, state: held } : null,
    );
    const current = new Map(agents.map((a, i) => [a, states[i]]));
    return { ...order, stateOf: (a: AgentRecord) => current.get(a) ?? "idle" };
  }, [agents, states, selected, held]);
  useEffect(() => {
    placed.current = new Map(
      agents.map((a, i) => [keyOf(a), a === selected && held ? held : states[i]]),
    );
  });
  return work;
}
