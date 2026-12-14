// @vitest-environment happy-dom
// The chip is a link only where the board it leads to opens: a device paired
// to observe reads the ticket but is refused the board, so it gets the name
// and the preview without a button that does nothing.

import { beforeEach, describe, expect, it, vi } from "vitest";

const gate = vi.hoisted(() => ({ reason: null as string | null }));
vi.mock("@/store/capabilities", async (original) => ({
  ...(await original<typeof import("@/store/capabilities")>()),
  useGate: () => gate.reason,
}));

import type { ProjectRef, RoadmapItem, Workspace } from "@/api";
import { useAppStore } from "@/store";
import { fireEvent, render, screen } from "@/test/render";
import { RoadmapChip } from "./index";

const item = {
  id: "i1",
  project_id: "p1",
  code: "FLT-7",
  title: "Show the ticket in the workspace",
  why: "Inside a workspace nothing says which ticket it is for.",
  status: "active",
  accept: [],
} as unknown as RoadmapItem;

beforeEach(() => {
  gate.reason = null;
  useAppStore.setState(useAppStore.getInitialState(), true);
  useAppStore.setState({
    workspace: {
      repos: ["/w/fletch"],
      projects: [
        { path: "/w/fletch", name: "fletch", project_id: "p1", label: null } as ProjectRef,
      ],
      agents: [],
    } as unknown as Workspace,
  });
});

describe("RoadmapChip", () => {
  it("links to the board where the board opens", () => {
    render(<RoadmapChip item={item} />);
    expect(screen.getByText(item.title).closest(".rm-chip")?.tagName).toBe("BUTTON");
  });

  it("names the ticket without a link where the board is closed to this device", () => {
    gate.reason = "This host is too old to drive a roadmap board.";
    render(<RoadmapChip item={item} />);

    const chip = screen.getByText(item.title).closest(".rm-chip");
    expect(chip?.tagName).toBe("SPAN");
    fireEvent.mouseEnter(chip as Element);
    expect(document.querySelector(".rm-chip-card .rm-why")?.textContent).toBe(item.why);
  });
});
