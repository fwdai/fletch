import type { ReactNode } from "react";
import { WORK_STATE_LABEL, type WorkState } from "@/workState";

/** A project group's rows in one work state, under a quiet label with their
 *  count. The label is no stop for the arrow keys: they step row to row. */
export function WorkSection({
  state,
  count,
  children,
}: {
  state: WorkState;
  count: number;
  children: ReactNode;
}) {
  return (
    <div className="agents-sec">
      <div className="agents-sec-h text-xs">
        {WORK_STATE_LABEL[state]}
        <span className="mono">{count}</span>
      </div>
      {children}
    </div>
  );
}
