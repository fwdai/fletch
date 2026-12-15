import type { AgentRecord, RoadmapItem } from "@/api";
import { titleOf } from "./select";

/** What the work is, in the app's serif, and the one line of why under it:
 *  the roadmap item's, or the agent's own title over its first prompt. The
 *  line is clamped; hovering it shows the whole of it. */
export function Title({ agent, item }: { agent: AgentRecord; item: RoadmapItem | null }) {
  const { title, why } = titleOf(agent, item);
  return (
    <header className="wp-title">
      <h1 className="wp-h1">{title}</h1>
      {why && (
        <p className="wp-why" title={why}>
          {why}
        </p>
      )}
    </header>
  );
}
