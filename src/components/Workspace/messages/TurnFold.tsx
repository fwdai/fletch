// A finished turn's work — what the agent did and said between the prompt and
// its closing words — as one line, in a run's own words: what it changed, ran
// and looked at, and how many steps that took. Opened, the rows it stands in
// for, exactly as they read unfolded (RowView). A find query that matches
// inside opens it, and so does a reveal request for a tool call it holds, the
// way either opens a run.

import { memo, useContext, useMemo } from "react";
import { Loader } from "@/components/ui/Loader";
import { plural } from "@/util/format";
import {
  DeepOpen,
  DisclosureBody,
  useDisclosure,
  useFocusInside,
  useRevealed,
  useRevealedProse,
} from "./Disclosure";
import { RowEnv, useTranscriptHost } from "./host";
import { RowView, rowViewKey } from "./RowView";
import type { TurnFold as Fold, Row } from "./rows";
import { StepGlyph, SummaryLine } from "./StepGroup";
import { isStep, runIcon, summarizeSteps, summaryParts } from "./steps";

export const TurnFold = memo(function TurnFold({
  fold,
  agentId,
}: {
  fold: Fold;
  agentId?: string;
}) {
  const { open, deep, instant, reveal, toggle } = useDisclosure();
  // A short query opens the fold for its prose alone; the runs inside stay shut.
  const anyRevealed = useRevealed(fold.items);
  const revealed = useRevealedProse(fold.items) || anyRevealed;
  useFocusInside(agentId, fold.items, reveal);
  const shown = open || revealed;

  // The line counts the steps alone; the prose between them is in the rows.
  const { taskFor } = useTranscriptHost();
  const steps = useMemo(() => fold.items.filter(isStep), [fold.items]);
  const summary = useMemo(() => summarizeSteps(steps, taskFor), [steps, taskFor]);
  const parts = useMemo(() => summaryParts(summary), [summary]);

  return (
    <div className={shown ? "steprun turnfold is-open" : "steprun turnfold"}>
      <button type="button" className="steprun-head" aria-expanded={shown} onClick={toggle}>
        <StepGlyph icon={runIcon(steps, summary)} />
        <span className="steprun-text">
          <SummaryLine parts={parts} />
        </span>
        {summary.running > 0 && (
          <span className="steprun-aside">
            <Loader variant="muted" size="sm" />
            {summary.running} running
          </span>
        )}
        <span className="steprun-aside">{plural(summary.steps, "step")}</span>
      </button>
      <DisclosureBody
        open={shown}
        instant={instant || (revealed && !open)}
        className="turnfold-body"
      >
        <DeepOpen.Provider value={deep}>
          <FoldRows rows={fold.rows} />
        </DeepOpen.Provider>
      </DisclosureBody>
    </div>
  );
});

/** The folded rows, read off the transcript (RowEnv) only while open. */
function FoldRows({ rows }: { rows: Row[] }) {
  const env = useContext(RowEnv);
  if (!env) return null;
  return rows.map((row) => <RowView key={rowViewKey(row, env.items)} row={row} />);
}
