import { useMemo } from "react";
import type { AgentRecord } from "@/api";
import { buildFooter, type FooterAction } from "@/components/RightPanel/GitPanel/footerModel";
import { useGitPanelData } from "@/components/RightPanel/GitPanel/hooks/useGitPanelData";
import {
  buildLadder,
  type LadderInput,
  type LadderRow,
} from "@/components/RightPanel/GitPanel/ladderModel";
import { useAppStore } from "@/store";
import { useGate } from "@/store/capabilities";
import { checkoutBase } from "@/util/prState";

export interface Landing {
  /** The Git panel's ladder: changes, commits, pull request, checks, review. */
  rows: LadderRow[];
  /** The primary action of the panel's footer for the same state. */
  next: FooterAction;
}

/** The workspace's way to landing, for its primary checkout — the working
 *  tree and the focused PR, if any — on the panel's default lane: its ladder
 *  (`buildLadder`) and its footer's next step (`buildFooter`), from one input.
 *  A pure read of what `useFocusedGitSync` already keeps current for the agent
 *  on screen, so it starts no reads of its own. No rows until the checkout's
 *  git state has loaded. The footer's next step is the agent writing the
 *  commit message, as it is until the user opens the panel's message field. */
export function useLanding(agent: AgentRecord): Landing {
  const { gitState, prState, checks, comments, mergeState } = useGitPanelData(agent.id);
  const review = useAppStore((s) => s.reviews[agent.id] ?? null);
  const reviewGate = useGate("review");
  const commitMode = useAppStore((s) => s.gitCommitAction);
  const githubConnected = useAppStore((s) => s.github?.authenticated ?? false);
  const base = checkoutBase(prState, agent.repos[0], gitState?.parent_branch) || "main";
  return useMemo(() => {
    const input: LadderInput = {
      git: gitState,
      pr: prState,
      checks,
      mergeState,
      comments,
      base,
      review,
      canReview: reviewGate === null,
    };
    const { primary } = buildFooter({
      ...input,
      commitMode,
      customActive: false,
      githubConnected,
      hasOrigin: gitState?.has_origin ?? true,
      reviewMenu: { state: review, reviewerName: null, refusal: reviewGate },
    });
    return { rows: buildLadder(input), next: primary };
  }, [
    gitState,
    prState,
    checks,
    mergeState,
    comments,
    base,
    review,
    reviewGate,
    commitMode,
    githubConnected,
  ]);
}
