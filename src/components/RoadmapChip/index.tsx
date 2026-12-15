// A roadmap item, named the way the board names it — code and title — on a
// surface that is doing the item's work: the run monitor of a run dispatched
// for it (`wf_run.roadmap_item_id`, migration 0028), and the workspace of the
// agent stamped on it (`roadmap_items.agent_id`). The chip jumps to the board's
// own row, expanded and ringed (see `ui.focusRoadmapItem`), and hovering it
// shows the ticket's why and acceptance criteria (TicketCard).
//
// The caller hands in the row and keeps it live — `useRoadmapRow` by id for a
// run, `useItemsByAgent` for an agent (src/roadmapRows.ts, the same
// `roadmap:item` stream the board rides) — because every word on the chip can
// change while it is on screen: an accepted PM retitle changes the title, and
// the merge sweep shipping the item changes where (or whether) the chip can go.
// A caller with no row renders no chip — a dead link is worse than no link.

import { useRef, useState } from "react";
import type { RoadmapItem } from "@/api";
import { Icon } from "@/components/Icon";
import { useAppStore } from "@/store";
import { useGate } from "@/store/capabilities";
import { TicketCard } from "./TicketCard";

export function RoadmapChip({
  item,
  compact = false,
}: {
  item: RoadmapItem;
  /** The code alone, for a surface whose own title already says the item's
   *  (the work page); the card still names it in full. */
  compact?: boolean;
}) {
  // The project screen is keyed by a repo path, so the jump needs the project's
  // primary repo — the first pinned repo that maps to it, which is exactly what
  // the sidebar's project group is keyed on.
  const repoPath = useAppStore(
    (s) => s.workspace?.projects.find((p) => p.project_id === item.project_id)?.path ?? null,
  );
  const focusRoadmapItem = useAppStore((s) => s.focusRoadmapItem);
  const boardOpens = useGate("roadmap") === null;
  const buttonRef = useRef<HTMLButtonElement>(null);
  const spanRef = useRef<HTMLSpanElement>(null);
  const [cardOpen, setCardOpen] = useState(false);

  // A ticket with nothing beyond its title has no card to show.
  const brief = Boolean(item.why) || item.accept.length > 0;
  const hover = brief
    ? {
        onMouseEnter: () => setCardOpen(true),
        onMouseLeave: () => setCardOpen(false),
        onFocus: () => setCardOpen(true),
        onBlur: () => setCardOpen(false),
      }
    : {};
  const body = (
    <>
      <Icon name="map" size={11} />
      <span className="mono">{item.code}</span>
      {!compact && <span className="truncate">{item.title}</span>}
    </>
  );
  // Nowhere to go in three cases, and the item is still worth naming in each.
  // No pinned repo for the project (it was unpinned, or a run outlived it). The
  // item shipped: a `done` row leaves the board entirely, so the jump would
  // open the roadmap and land on nothing — the common case for a finished run.
  // Or this host's board is closed to the device (`openRoadmap` refuses it), as
  // on one paired only to observe, which reads the ticket but not the board.
  // Derived from the live row, so a sweep that ships the item mid-view turns
  // the button into that statement rather than leaving a click that does nothing.
  const linked = boardOpens && repoPath !== null && item.status !== "done";
  return (
    <>
      {linked ? (
        <button
          ref={buttonRef}
          type="button"
          className="rm-chip"
          // The card, when there is one, is what hovering says.
          title={brief ? undefined : `Show ${item.code} on the roadmap`}
          onClick={() => focusRoadmapItem(repoPath, item.code)}
          {...hover}
        >
          {body}
        </button>
      ) : (
        <span ref={spanRef} className="rm-chip" {...hover}>
          {body}
        </span>
      )}
      {cardOpen && <TicketCard item={item} anchorRef={linked ? buttonRef : spanRef} />}
    </>
  );
}
