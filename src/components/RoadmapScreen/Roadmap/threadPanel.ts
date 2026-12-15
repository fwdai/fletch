// Whether the PM thread is open beside the board — the one answer the column
// layout and the header's "Plan with PM" switch both read, so the switch can
// never say closed over an open thread.

import type { BoardLoad } from "@/roadmapRows";

export interface ThreadPanel {
  open: boolean;
  /** Opened by the board rather than by the preference: an empty board keeps
   *  the thread open, so the switch shows it open and does not close it. */
  pinned: boolean;
}

/** The thread follows the user's persisted preference, except on a board that
 *  was read and holds nothing: there the PM is how the project starts, so the
 *  thread is open whatever the preference says, and the preference rules again
 *  once anything lands on the board (a proposal included). Speaking to
 *  the PM there — starting a chat, or sending in one — sets the preference to
 *  open (see `Roadmap`), so the first proposal does not close the conversation
 *  that produced it.
 *
 *  "Read" is `rowsLoad === "loaded"`, never `blank` alone — a board not read
 *  yet, a failed read and a repo with no project (nobody to talk to) all look
 *  blank too, and none of them may open the thread. */
export function threadPanel(
  preferred: boolean,
  board: { blank: boolean; rowsLoad: BoardLoad | undefined },
): ThreadPanel {
  const pinned = board.blank && board.rowsLoad === "loaded";
  return { open: preferred || pinned, pinned };
}
