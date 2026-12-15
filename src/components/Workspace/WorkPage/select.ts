// The work page's derivations, store-free: what the page is titled, which of
// the five stages the work is at (from the Git panel's ladder rows), what the
// agent last concluded, and what a running or waiting turn shows.

import type { AgentRecord, GitState, RoadmapItem, ShortStats } from "@/api";
import type { LadderRow } from "@/components/RightPanel/GitPanel/ladderModel";
import type { ViewItem } from "@/components/Workspace/messages/pair";
import { closingWords, turnSpans } from "@/components/Workspace/messages/rows";
import { isStep } from "@/components/Workspace/messages/steps";
import { isUserInputTool } from "@/components/Workspace/messages/UserInput/parse";
import { agentTitle } from "@/util/agentTitle";
import { stripInjectedInstructions, stripSystemTurnMarker } from "@/util/instructions";

/** Whether `agent` opens on its work page: a sidebar workspace doing a piece
 *  of work. A chat a surface owns opens as the chat it is — the local
 *  reviewer's hidden chat (no sidebar row), a purpose-tagged workspace (a PM
 *  chat), a workflow run's step agent. */
export function opensOnWork(
  agent: Pick<AgentRecord, "purpose" | "owner_run_id">,
  onSidebar: boolean,
): boolean {
  return onSidebar && !agent.purpose && !agent.owner_run_id;
}

/** The page's title and the line under it: the roadmap item's title and why
 *  for an agent working one; else the agent's title (`agentTitle`, the
 *  sidebar's rule) and its first prompt as the user wrote it. */
export function titleOf(
  agent: Pick<AgentRecord, "title" | "task">,
  item: RoadmapItem | null,
): { title: string; why: string | null } {
  if (item) return { title: item.title, why: item.why || null };
  const prompt = stripSystemTurnMarker(stripInjectedInstructions(agent.task));
  return { title: agentTitle(agent), why: prompt || null };
}

export type Stage = "brief" | "build" | "verify" | "review" | "ship";

export const STAGES: readonly Stage[] = ["brief", "build", "verify", "review", "ship"];

export const STAGE_LABEL: Record<Stage, string> = {
  brief: "Brief",
  build: "Build",
  verify: "Verify",
  review: "Review",
  ship: "Ship",
};

/** Where the work is on its way from brief to shipped, read off the ladder
 *  (`buildLadder`); null before the checkout's git state has loaded (no rows).
 *
 *  - ship: the pull request merged, with nothing since — work in the tree or
 *    commits on top of it is a build again, whatever the old PR says.
 *  - With a pull request open (the ladder has a Checks row only then): build
 *    while the next step is the tree's own (uncommitted or unpushed work on
 *    top of it); verify while checks, the review or the PR itself are running
 *    or want attention (failing or pending checks, findings, behind or in
 *    conflict with its base, a draft, an approval to get); review when
 *    nothing stands in the way and the merge is the user's.
 *  - Without one: build once there is work — changes, commits, or a proposal
 *    the ladder wants opened (a follow-up after a merge among them) — and
 *    brief before any. */
export function stageOf(rows: readonly LadderRow[]): Stage | null {
  if (rows.length === 0) return null;
  const row = (key: LadderRow["key"]) => rows.find((r) => r.key === key);
  const pr = row("pr");
  const next = rows.find((r) => r.current)?.key;
  const ownWork = next === "changes" || next === "commits";
  if (pr?.mark === "done" && pr.tone === "merged") return ownWork ? "build" : "ship";
  if (row("checks")) {
    if (ownWork) return "build";
    const held = rows.some(
      (r) =>
        (r.key === "pr" || r.key === "checks" || r.key === "review") &&
        (r.mark === "attention" || r.mark === "running"),
    );
    return held ? "verify" : "review";
  }
  const worked = rows.some(
    (r) => (r.key === "changes" || r.key === "commits" || r.key === "pr") && r.mark !== "idle",
  );
  return worked ? "build" : "brief";
}

/** The question or plan the agent is waiting on the user for: the last
 *  user-input call of the turn the agent is on (from `openTurnStart`) that has
 *  no answer. Null when there is none. */
export function pendingQuestion(
  items: readonly ViewItem[],
  openTurnStart: number,
): Extract<ViewItem, { kind: "tool_pair" }> | null {
  for (let i = items.length - 1; i >= openTurnStart; i -= 1) {
    const it = items[i];
    if (it.kind === "tool_pair" && isUserInputTool(it.call.name) && !it.result) return it;
  }
  return null;
}

/** The run of steps the log ends on — a follow-up queued below it aside —
 *  which is what a live turn is doing; empty when it ends on anything else. */
export function tailSteps(items: readonly ViewItem[]): ViewItem[] {
  let end = items.length;
  while (end > 0 && items[end - 1].kind === "queued_message") end -= 1;
  let start = end;
  while (start > 0 && isStep(items[start - 1])) start -= 1;
  return items.slice(start, end);
}

/** What the agent concluded last: the closing words of the latest turn that
 *  has ended — the one before the open turn while one is `open` (running, or
 *  paused on a question). Null with none, and while the first turn runs. */
export function outcomeOf(items: ViewItem[], open: boolean): string | null {
  const spans = turnSpans(items);
  const span = spans[spans.length - (open ? 2 : 1)];
  return span ? closingWords(items, span) || null : null;
}

/** The working tree's uncommitted changes: the focused checkout's git state,
 *  else the shortstats the sidebar shows; null with nothing uncommitted. */
export function changesOf(
  git: GitState | null,
  stats: ShortStats | null,
): { files: number; additions: number; deletions: number } | null {
  const changes = git
    ? { files: git.files.length, additions: git.additions, deletions: git.deletions }
    : stats
      ? { files: stats.file_count, additions: stats.additions, deletions: stats.deletions }
      : null;
  return changes && changes.files > 0 ? changes : null;
}
