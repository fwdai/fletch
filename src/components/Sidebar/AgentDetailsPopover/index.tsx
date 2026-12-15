import type { RefObject } from "react";
import type { ContextState } from "@/adapters/usage";
import type { AgentRecord, RoadmapItem } from "@/api";
import { AgentIdentityChip, useAgentIdentityLabel } from "@/components/AgentIdentityChip";
import { IsolationDetail } from "@/components/TitleBar/WorkspaceStatus/IsolationDetail";
import { AnchoredPopover } from "@/components/ui";
import { providerLabel } from "@/data/providers";
import { formatCost, formatTokens } from "@/util/format";
import type { AgentPr } from "@/util/prState";
import type { WorkState } from "@/workState";
import type { SubagentChild } from "../subagentChildren";
import { Fact } from "./Fact";
import { WorkPart } from "./WorkPart";

export interface AgentStats {
  launched: string;
  runtime: string;
  /** Context-window fill in tokens, or null when it isn't known. */
  contextTokens: number | null;
  /** Context window size in tokens (provider-reported or default). */
  contextWindow: number;
  /** Percentage of the window in use, or null when the fill isn't known —
   *  never coerce that to 0, which reads as "empty" rather than "unknown". */
  contextPct: number | null;
  contextState: ContextState;
  /** Cumulative session totals, or null when the agent reports no usage. */
  totalInput: number | null;
  totalOutput: number | null;
  /** Cumulative dollar cost, or null when no usage / the agent doesn't report cost. */
  costUsd: number | null;
}

/** The agent row's one details card, floated off its state glyph
 *  (`anchorRef`) on hover or keyboard focus: everything the one-line row
 *  leaves out, and the glyph's description (`id`) to assistive tech. Dense, in
 *  three parts, each fact under what it is about: the work (its state and
 *  what came of it, see `WorkPart`), the sandbox, its state and since when the
 *  workspace has run, then the agent in it and what that has used. Display
 *  only, but the pointer can move into it to select text. */
export function AgentDetailsPopover({
  id,
  agent,
  state,
  item,
  prs,
  subagents,
  stats,
  anchorRef,
}: {
  id: string;
  agent: AgentRecord;
  state: WorkState;
  item?: RoadmapItem;
  prs: readonly AgentPr[];
  subagents: SubagentChild[];
  stats: AgentStats;
  anchorRef: RefObject<HTMLElement | null>;
}) {
  const provider = providerLabel(agent.provider);
  // The custom agent's name, the model and the effort; just the provider's
  // name again until a model is known.
  const identity = useAgentIdentityLabel(agent);
  // The fill and its share of the window on one line; the bar draws the share.
  const contextLabel =
    stats.contextTokens != null
      ? [
          `${formatTokens(stats.contextTokens)} / ${formatTokens(stats.contextWindow)}`,
          stats.contextPct != null && `${stats.contextPct}%`,
        ]
          .filter(Boolean)
          .join(" · ")
      : stats.contextState === "reset"
        ? "compacted"
        : "—";
  const ioLabel =
    stats.totalInput != null && stats.totalOutput != null
      ? `${formatTokens(stats.totalInput)} in · ${formatTokens(stats.totalOutput)} out`
      : "—";

  return (
    <AnchoredPopover
      anchorRef={anchorRef}
      id={id}
      role="tooltip"
      className="ag-details-pop"
      // Body-level in the DOM, but still the row's child to React: a click
      // here would otherwise select the row.
      onClick={(e) => e.stopPropagation()}
    >
      <WorkPart agent={agent} state={state} item={item} prs={prs} subagents={subagents} />
      <div className="ws-pop-div" />
      <IsolationDetail agent={agent} compact>
        <div className="st-rows">
          <Fact label="Launched">{stats.launched}</Fact>
          <Fact label="Runtime">{stats.runtime}</Fact>
        </div>
      </IsolationDetail>
      <div className="ws-pop-div" />
      <div className="ws-pop-iso">
        <AgentIdentityChip agent={agent} size={12} tip={false} />
        <div className="ws-pop-iso-text">
          <div className="ws-pop-iso-title">{provider}</div>
          {identity !== provider && <div className="ws-pop-iso-hint">{identity}</div>}
          <div className="st-rows">
            <Fact label="Context">{contextLabel}</Fact>
            {/* Drawn only with a share to draw: an empty track between two
                rows reads as a second divider. */}
            {stats.contextPct != null && (
              <div className="st-bar">
                <div className="st-bar-fill" style={{ width: `${stats.contextPct}%` }} />
              </div>
            )}
            <Fact label="Tokens">{ioLabel}</Fact>
            {stats.costUsd != null && stats.costUsd > 0 && (
              <Fact label="Cost">{formatCost(stats.costUsd)}</Fact>
            )}
          </div>
        </div>
      </div>
    </AnchoredPopover>
  );
}
