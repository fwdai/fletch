import { useEffect, useMemo, useRef } from "react";
import type { AgentRecord, RoadmapItem } from "@/api";
import { buildingAgent } from "@/components/RoadmapScreen/Roadmap/builders";
import { useAcrossHosts } from "@/store";
import type { EnvironmentId } from "@/store/environments";
import { agentWorkState, type WorkState } from "@/workState";
import { type SectionedAgents, sectionAgents } from "./sections";

interface Options {
  /** The host each row runs on, whose store its state is read from. */
  hostOf: (a: AgentRecord) => EnvironmentId;
  /** The roadmap item the row's agent is stamped on, where the group reads
   *  that board: an item the queue is building with it. */
  itemOf: (a: AgentRecord) => RoadmapItem | undefined;
  /** The selected row, when it is one of `agents`. */
  selected: AgentRecord | undefined;
}

/** A group's rows by where their work stands (`sectionAgents`), from one
 *  subscription for the group, each row read on the host it runs on. The
 *  selected row is held in the section it was last shown in. */
export function useWorkSections(
  agents: readonly AgentRecord[],
  { hostOf, itemOf, selected }: Options,
): SectionedAgents {
  const states = useAcrossHosts((view) =>
    agents.map((a) => {
      const item = itemOf(a);
      const building = item !== undefined && buildingAgent(item) === a.id;
      return agentWorkState(view(hostOf(a)), a, building);
    }),
  );
  // The state each row was last shown in, by host and id: a record is
  // replaced with every snapshot, and ids repeat across hosts.
  const shown = useRef<ReadonlyMap<string, WorkState>>(new Map());
  const keyOf = (a: AgentRecord) => `${hostOf(a)}:${a.id}`;
  const held = selected && shown.current.get(keyOf(selected));
  const sectioned = useMemo(
    () => sectionAgents(agents, states, selected && held ? { agent: selected, state: held } : null),
    [agents, states, selected, held],
  );
  useEffect(() => {
    shown.current = new Map(
      agents.map((a, i) => [keyOf(a), a === selected && held ? held : states[i]]),
    );
  });
  return sectioned;
}
