import type { ViewItem } from "@/components/Workspace/messages/pair";
import { UserInput } from "@/components/Workspace/messages/UserInput";
import { isUserInputTool } from "@/components/Workspace/messages/UserInput/parse";
import type { WorkState } from "@/workState";
import { LiveLine } from "./LiveLine";
import { NextStep } from "./NextStep";
import { StageTrack } from "./StageTrack";
import { stageOf } from "./select";
import type { Landing } from "./useLanding";

/** The one thing the work needs now, under the stage it is at: the question
 *  or plan the agent is waiting on, answered right here with the
 *  conversation's own card; while a turn runs, what it is doing and Stop;
 *  otherwise where it stands and the next step. Nothing until there is
 *  something to say. */
export function DecisionCard({
  agentId,
  state,
  landing,
  question,
  live,
  onOpenGit,
}: {
  agentId: string;
  state: WorkState;
  landing: Landing;
  /** The question or plan the agent is waiting on (`pendingQuestion`). */
  question: Extract<ViewItem, { kind: "tool_pair" }> | null;
  /** The running turn, while one runs. */
  live: { items: ViewItem[]; startedAt: number | undefined } | null;
  onOpenGit: (() => void) | null;
}) {
  const stage = stageOf(landing.rows);
  const body =
    question && isUserInputTool(question.call.name) ? (
      <UserInput
        tool={question.call.name}
        call={question.call}
        result={question.result}
        agentId={agentId}
      />
    ) : live ? (
      <LiveLine agentId={agentId} items={live.items} startedAt={live.startedAt} />
    ) : (
      <NextStep rows={landing.rows} next={landing.next} onOpenGit={onOpenGit} />
    );
  // No stage is no ladder yet (git state not loaded): no next step either.
  if (!stage && !question && !live) return null;
  return (
    <section className={`wp-decision s-${state}`}>
      {stage && <StageTrack stage={stage} state={state} />}
      {body}
    </section>
  );
}
