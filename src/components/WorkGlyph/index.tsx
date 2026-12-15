import { WORK_STATE_LABEL, type WorkState } from "@/workState";

/** Where a unit of work stands, as one small mark: an amber dot that needs the
 *  user, a turning green ring that is working, a blue diamond ready to check, a
 *  merged-purple dot shipped, a hollow grey ring idle. Named for assistive
 *  tech by its label; a surface that wants the label on hover says so itself. */
export function WorkGlyph({ state }: { state: WorkState }) {
  return (
    <span className={`work-glyph ${state}`} role="img" aria-label={WORK_STATE_LABEL[state]}>
      <i />
    </span>
  );
}
