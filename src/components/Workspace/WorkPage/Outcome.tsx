import { useRef, useState } from "react";
import { Markdown } from "@/components/Markdown";
import { Button } from "@/components/ui/Button";
import { useClipped } from "./useClipped";

/** What the agent concluded last (`outcomeOf`), in the conversation's own
 *  markdown, clamped to a few lines that open in place. */
export function Outcome({ text }: { text: string | null }) {
  // A new outcome starts clamped again.
  return text ? <OutcomeText key={text} text={text} /> : null;
}

function OutcomeText({ text }: { text: string }) {
  const [all, setAll] = useState(false);
  const ref = useRef<HTMLDivElement>(null);
  const clipped = useClipped(ref, !all);
  return (
    <section className="wp-outcome">
      <div ref={ref} className={all ? "wp-outcome-text m-agent is-all" : "wp-outcome-text m-agent"}>
        <Markdown>{text}</Markdown>
      </div>
      {(clipped || all) && (
        <Button variant="link" size="sm" className="wp-outcome-more" onClick={() => setAll(!all)}>
          {all ? "Show less" : "Show all"}
        </Button>
      )}
    </section>
  );
}
