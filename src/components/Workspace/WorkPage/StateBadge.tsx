import { WORK_STATE_LABEL, type WorkState } from "@/workState";

/** Where the work stands, in the one vocabulary every surface uses: a glyph
 *  and the label, in the state's colour (`.work-state`, WorkPage.css). */
export function StateBadge({ state }: { state: WorkState }) {
  return (
    <span className={`work-state s-${state}`}>
      <span className="work-state-glyph" aria-hidden>
        <i />
      </span>
      {WORK_STATE_LABEL[state]}
    </span>
  );
}
