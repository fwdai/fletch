import type { RefObject } from "react";
import type { RoadmapItem } from "@/api";
import { AnchoredPopover } from "@/components/ui";
import { TicketBrief } from "./TicketBrief";

/** How many acceptance criteria the card lists before it counts the rest. */
const ACCEPT_SHOWN = 5;

/** The ticket behind a roadmap chip, floated off it (`anchorRef`) on hover:
 *  the title, why the item is on the board, and what has to be true for it to
 *  be done — the same why and checklist the board's card expands to, and the
 *  brief the agent or run was given.
 *
 *  A preview: it closes when the pointer leaves the chip, so it cannot scroll.
 *  A long ticket is clamped (see `.rm-chip-card`) and says what it left out;
 *  the whole of it is on the board. */
export function TicketCard({
  item,
  anchorRef,
}: {
  item: RoadmapItem;
  anchorRef: RefObject<HTMLElement | null>;
}) {
  const accept = item.accept.slice(0, ACCEPT_SHOWN);
  const more = item.accept.length - accept.length;
  return (
    <AnchoredPopover anchorRef={anchorRef} className="rm-chip-card" role="tooltip">
      <div className="rm-chip-card-h text-sm">
        <span className="mono">{item.code}</span> {item.title}
      </div>
      <TicketBrief why={item.why} accept={accept} />
      {more > 0 && <div className="rm-chip-card-more text-xs">+{more} more on the board</div>}
    </AnchoredPopover>
  );
}
