import type { FooterAction } from "@/components/RightPanel/GitPanel/footerModel";
import type { LadderRow } from "@/components/RightPanel/GitPanel/ladderModel";
import { Button } from "@/components/ui/Button";

/** Where the work stands in one line — the Git panel's ladder row its next
 *  step is about, in that row's words — and that next step as the one button
 *  the panel's footer leads with. The button opens the Git panel, where the
 *  step runs from its footer: running it from here would take the footer's
 *  whole dispatch (the commit draft, the lane, the busy lock) a second time.
 *  A quiet step (the footer's ghost tone: a sync, a look on GitHub) gets no
 *  button, and neither does any without a Git tab to open. */
export function NextStep({
  rows,
  next,
  onOpenGit,
}: {
  rows: LadderRow[];
  next: FooterAction;
  onOpenGit: (() => void) | null;
}) {
  const current = rows.find((r) => r.current);
  const action =
    onOpenGit && next.key !== "loading" && (next.tone ?? "accent") !== "ghost" ? next : null;
  if (!current && !action) return null;
  return (
    <div className="wp-say-row">
      {current && (
        <p className="wp-say">
          {current.title}
          <span className={current.tone ? `m-${current.mark} t-${current.tone}` : undefined}>
            {" · "}
            {current.summary}
          </span>
        </p>
      )}
      {action && onOpenGit && (
        <Button variant="primary" className="wp-act" onClick={onOpenGit} tip="Opens the Git panel">
          {action.label}…
        </Button>
      )}
    </div>
  );
}
