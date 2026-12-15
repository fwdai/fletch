import { Button } from "@/components/ui/Button";
import { Loader } from "@/components/ui/Loader";
import { useSteady } from "@/components/Workspace/messages/Disclosure";
import type { ViewItem } from "@/components/Workspace/messages/pair";
import { liveActivity } from "@/components/Workspace/messages/steps";
import { LiveTimer } from "@/components/Workspace/RunTimer";
import { useAppStore } from "@/store";
import { tailSteps } from "./select";

/** What a running turn is doing now, the way its run of steps says it in the
 *  conversation (`liveActivity`, held long enough to read), how long the turn
 *  has run, and Stop — the composer's own. Between two calls, the turn's own
 *  label ("Working", "Compacting"). */
export function LiveLine({
  agentId,
  items,
  startedAt,
}: {
  agentId: string;
  items: ViewItem[];
  startedAt: number | undefined;
}) {
  const busyLabel = useAppStore((s) => s.busyLabel[agentId]);
  const stop = useAppStore((s) => s.stop);
  const raw = liveActivity(tailSteps(items));
  const activity = useSteady(raw, raw.label, raw.idle);
  return (
    <div className="wp-live">
      <Loader variant="inherit" className="wp-live-dots" aria-hidden />
      <span className="wp-live-label">
        <span className="steprun-live">
          {activity.idle ? (busyLabel ?? "Working") : activity.label}
        </span>
        {startedAt != null && (
          <>
            <span className="wp-live-sep">·</span>
            <LiveTimer startedAt={startedAt} />
          </>
        )}
      </span>
      <Button variant="outline" size="sm" className="wp-live-stop" onClick={() => stop(agentId)}>
        Stop
      </Button>
    </div>
  );
}
