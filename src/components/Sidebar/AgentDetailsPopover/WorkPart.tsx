import type { AgentRecord, RoadmapItem, ShortStats } from "@/api";
import { WorkGlyph } from "@/components/WorkGlyph";
import { useAppStore } from "@/store";
import type { AgentPr } from "@/util/prState";
import { WORK_STATE_LABEL, type WorkState } from "@/workState";
import { autopilotSignal, autopilotTip } from "../autopilotSignal";
import { PrPill } from "../PrPill";
import { failedTip, runningTip, type SubagentChild } from "../subagentChildren";
import { Fact } from "./Fact";

/** The details card's first part: where the work stands, and the facts about
 *  it the one-line row leaves out — the ticket, the codename and branch, what
 *  came of it, what runs beside it. */
export function WorkPart({
  agent,
  state,
  item,
  prs,
  subagents,
}: {
  agent: AgentRecord;
  state: WorkState;
  item?: RoadmapItem;
  prs: readonly AgentPr[];
  subagents: SubagentChild[];
}) {
  const pending = useAppStore((s) => s.pendingToolUse[agent.id]);
  const unseen = useAppStore((s) => s.unseenResults[agent.id] ?? false);
  const shortstats = useAppStore((s) => s.gitShortstats[agent.id]);
  // The map is selected whole (a stable reference) and the derivation runs
  // outside the selector.
  const autopilotStates = useAppStore((s) => s.autopilot);
  const autopilot = autopilotSignal(autopilotStates, agent.id);
  // The dev server for this checkout, and the port on this Mac that reaches it.
  const runLive = useAppStore((s) => {
    const phase = s.runs[agent.id]?.phase;
    return phase === "setup" || phase === "running";
  });
  const runPort = useAppStore((s) => s.runs[agent.id]?.port ?? null);

  // Why it is the user's: a question it is waiting on, or a turn nobody has
  // read. A failure says so on the row itself.
  const why =
    state !== "needs-you"
      ? null
      : pending && Object.keys(pending).length > 0
        ? "Waiting for user input"
        : unseen
          ? "New results to review"
          : null;
  const branch = agent.repos[0]?.branch;
  const hasChanges = !!shortstats && (shortstats.additions > 0 || shortstats.deletions > 0);
  const subRunning = subagents.filter((c) => c.running).length;
  const subFailed = subagents.filter((c) => c.failed).length;

  return (
    <div className="ws-pop-iso">
      <WorkGlyph state={state} />
      <div className="ws-pop-iso-text">
        <div className="ws-pop-iso-title">{WORK_STATE_LABEL[state]}</div>
        {why && <div className="ws-pop-iso-hint">{why}</div>}
        {autopilot && <div className="ws-pop-iso-hint">{autopilotTip(autopilot)}</div>}
        <div className="st-rows">
          {item && <Fact label="Item">{item.code}</Fact>}
          <Fact label="Codename">{agent.name}</Fact>
          {branch && <Fact label="Branch">{branch}</Fact>}
          {prs.length > 0 && (
            <Fact label="Pull request">
              <PrPill prs={prs} />
            </Fact>
          )}
          {hasChanges && (
            <Fact label="Changes">
              <DiffStat stats={shortstats} />
            </Fact>
          )}
          {runLive && <Fact label="Dev server">{runPort != null ? `:${runPort}` : "running"}</Fact>}
          {subRunning > 0 && (
            <Fact label="Sub-agents" tip={runningTip(subagents)}>
              {subRunning} running
            </Fact>
          )}
          {subFailed > 0 && (
            <Fact label="Sub-agents failed" tip={failedTip(subagents)}>
              {subFailed}
            </Fact>
          )}
        </div>
      </div>
    </div>
  );
}

function DiffStat({ stats }: { stats: ShortStats }) {
  return (
    <span className="a-diff" title={`${stats.file_count} file(s) changed`}>
      {stats.additions > 0 && <span className="add">+{stats.additions}</span>}
      {stats.additions > 0 && stats.deletions > 0 && " "}
      {stats.deletions > 0 && <span className="del">−{stats.deletions}</span>}
    </span>
  );
}
