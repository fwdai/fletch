import { describe, expect, it } from "vitest";
import { threadPanel } from "./threadPanel";

describe("threadPanel", () => {
  it("follows the preference on a board with something on it", () => {
    const board = { blank: false, rowsLoad: "loaded" } as const;
    expect(threadPanel(true, board)).toEqual({ open: true, pinned: false });
    expect(threadPanel(false, board)).toEqual({ open: false, pinned: false });
  });

  it("opens a board that was read and holds nothing, whatever the preference", () => {
    const board = { blank: true, rowsLoad: "loaded" } as const;
    expect(threadPanel(false, board)).toEqual({ open: true, pinned: true });
    expect(threadPanel(true, board)).toEqual({ open: true, pinned: true });
  });

  // Each of these is blank on screen, and forcing the thread open on one would
  // flash it at someone who has a roadmap, or open a chat with nobody to talk to.
  it("leaves a board that wasn't read as empty to the preference", () => {
    for (const rowsLoad of ["loading", "failed", undefined] as const) {
      expect(threadPanel(false, { blank: true, rowsLoad })).toEqual({ open: false, pinned: false });
      expect(threadPanel(true, { blank: true, rowsLoad })).toEqual({ open: true, pinned: false });
    }
  });
});
