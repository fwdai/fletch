import type { RefObject } from "react";
import type { RoadmapItem } from "@/api";
import { AnchoredPopover } from "@/components/ui";

/** The ticket behind a roadmap chip, floated off it (`anchorRef`) on hover:
 *  the whole title, why the item is on the board, and what has to be true for
 *  it to be done — the same why and checklist the board's card expands to, and
 *  the brief the agent or run was given. Display only. */
export function TicketCard({
  item,
  anchorRef,
}: {
  item: RoadmapItem;
  anchorRef: RefObject<HTMLElement | null>;
}) {
  return (
    <AnchoredPopover anchorRef={anchorRef} className="rm-chip-card" role="tooltip">
      <div className="rm-chip-card-h text-sm">
        <span className="mono">{item.code}</span> {item.title}
      </div>
      {item.why && <p className="rm-why text-sm">{item.why}</p>}
      {item.accept.length > 0 && (
        <ul className="rm-accept text-sm">
          {item.accept.map((a) => (
            <li key={a}>{a}</li>
          ))}
        </ul>
      )}
    </AnchoredPopover>
  );
}
