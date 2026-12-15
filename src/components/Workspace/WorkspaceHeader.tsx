import type { AgentRecord, RoadmapItem } from "@/api";
import { ContextBadge } from "@/components/ContextBadge";
import { PanelToggle } from "@/components/PanelToggle";
import { RoadmapChip } from "@/components/RoadmapChip";
import { agentTitle } from "@/util/agentTitle";
import type { WorkState } from "@/workState";
import { StateBadge } from "./WorkPage/StateBadge";

/** Header strip above the workspace body: the conversation's own line. Houses
 *  the left-sidebar toggle, the conversation's title, the roadmap item the
 *  agent is working when it is stamped on one, and what belongs to the
 *  conversation as a whole — the context badge — then the right-panel toggle. Where the conversation runs (project,
 *  workspace, git) is the title bar's to say, and whether the agent is working
 *  is said by the sidebar row, the title bar and the composer — and, over the
 *  work page, by the state this header carries at its right. A sub-agent
 *  thread's header (SubagentThread/ThreadHeader) keeps this exact skeleton —
 *  one line, led by the title — so stepping into and out of a thread moves
 *  nothing but the words. */
interface Props {
  agent: AgentRecord;
  /** The roadmap item the agent is working, resolved once for the pane (see
   *  Workspace) and kept live by its caller; null when none names it. */
  item: RoadmapItem | null;
  /** Where the work stands (the work page), said at the header's right. */
  state?: WorkState;
  /** The item's chip as its code alone, where the page under the header
   *  titles the work with the item's own title. */
  compactChip?: boolean;
}

export function WorkspaceHeader({ agent, item, state, compactChip = false }: Props) {
  const onWorkPage = state !== undefined;
  return (
    <div className="center-h flex-center">
      <PanelToggle side="left" />

      <div className="task">
        {onWorkPage ? (
          // The page under this header titles the work, so the header leads
          // with the workspace's handle instead of saying the title twice.
          <div className="t-name t-handle mono text-sm">
            <span title={`Workspace ${agent.name}`}>{agent.name}</span>
          </div>
        ) : (
          <div className="t-name">
            <span title={agentTitle(agent)}>{agentTitle(agent)}</span>
          </div>
        )}
      </div>

      {item && <RoadmapChip item={item} compact={compactChip} />}

      {/* Forking lives under each message (TurnFooter), where it has a point
          to fork from; the header carries what the conversation is using. */}
      <ContextBadge agent={agent} />

      {state && <StateBadge state={state} />}

      <PanelToggle side="right" />
    </div>
  );
}
