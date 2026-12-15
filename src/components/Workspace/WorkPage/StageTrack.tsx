import { Fragment } from "react";
import { Icon } from "@/components/Icon";
import type { WorkState } from "@/workState";
import { STAGE_LABEL, STAGES, type Stage } from "./select";

/** The five stages from brief to shipped on one line: the ones behind ticked,
 *  the current one ringed in the colour of where the work stands, the rest
 *  ahead of it quiet. In a narrow pane only the current one shows its name
 *  (WorkPage.css measures this track's own width); the others keep theirs
 *  for assistive tech. */
export function StageTrack({ stage, state }: { stage: Stage; state: WorkState }) {
  const at = STAGES.indexOf(stage);
  return (
    <div className="wp-track">
      <div className={`wp-stages s-${state}`}>
        {STAGES.map((s, i) => (
          <Fragment key={s}>
            {i > 0 && <span className={i <= at ? "wp-stage-ln done" : "wp-stage-ln"} />}
            <span
              className={i < at ? "wp-stage done" : i === at ? "wp-stage cur" : "wp-stage"}
              aria-current={i === at ? "step" : undefined}
            >
              <span className="wp-stage-dot" aria-hidden>
                {i < at && <Icon name="check" size={9} />}
              </span>
              <span className="wp-stage-name">{STAGE_LABEL[s]}</span>
            </span>
          </Fragment>
        ))}
      </div>
    </div>
  );
}
