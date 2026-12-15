// @vitest-environment happy-dom
// The workspace header of an agent stamped on a roadmap item names the item
// and jumps to it, its why and checklist a hover away; an agent no item names
// has a header like any other.

import { beforeEach, describe, expect, it, vi } from "vitest";

const board = vi.hoisted(() => ({ items: [] as RoadmapItem[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (op: string, args?: { projectId?: string }) =>
    Promise.resolve(
      op === "roadmap_list_items"
        ? board.items.filter((i) => i.project_id === args?.projectId)
        : undefined,
    ),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import type { AgentRecord, ProjectRef, RoadmapItem, Workspace } from "@/api";
import { useAppStore } from "@/store";
import { act, fireEvent, render, screen } from "@/test/render";
import { WorkspaceHeader } from "./WorkspaceHeader";

const agent = (id: string, title: string) =>
  ({
    id,
    project_id: "p1",
    name: id,
    provider: "claude",
    repos: [{ repo_path: "/w/fletch", subdir: "", branch: `feat/${id}` }],
    task: title,
    title,
    status: "idle",
    created_at: new Date().toISOString(),
  }) as AgentRecord;

const ticket = (over: Partial<RoadmapItem>) =>
  ({
    id: "i1",
    project_id: "p1",
    code: "FLT-7",
    title: "Show the ticket in the workspace",
    why: "Inside a workspace nothing says which ticket it is for.",
    status: "active",
    accept: ["The header names the item", "The sidebar row names the item"],
    agent_id: "fuji",
    created_at: 0,
    ...over,
  }) as RoadmapItem;

/** Let the board's read land. */
const settle = () => act(() => new Promise((r) => setTimeout(r, 0)));

beforeEach(() => {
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

describe("WorkspaceHeader", () => {
  it("names the item the agent is working and jumps to it on the board", async () => {
    board.items = [ticket({})];
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} />);

    const chip = (await screen.findByText("Show the ticket in the workspace")).closest(".rm-chip");
    expect(chip?.tagName).toBe("BUTTON");
    expect(chip?.textContent).toContain("FLT-7");
    // The agent's own title stays the header's title.
    expect(screen.getByText("Wire the header")).not.toBeNull();

    fireEvent.mouseEnter(chip as Element);
    const card = document.querySelector(".rm-chip-card");
    expect(card?.querySelector(".rm-why")?.textContent).toBe(
      "Inside a workspace nothing says which ticket it is for.",
    );
    expect(
      [...(card?.querySelectorAll(".rm-accept li") ?? [])].map((li) => li.textContent),
    ).toEqual(["The header names the item", "The sidebar row names the item"]);
    fireEvent.mouseLeave(chip as Element);
    expect(document.querySelector(".rm-chip-card")).toBeNull();

    fireEvent.click(chip as Element);
    expect(useAppStore.getState().projectScreen).toMatchObject({
      repoPath: "/w/fletch",
      view: "roadmap",
    });
    expect(useAppStore.getState().roadmapFocusCode).toBe("FLT-7");
  });

  it("previews a long ticket's first criteria and counts the rest", async () => {
    board.items = [ticket({ accept: ["a", "b", "c", "d", "e", "f", "g"] })];
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} />);

    const chip = (await screen.findByText("Show the ticket in the workspace")).closest(".rm-chip");
    fireEvent.mouseEnter(chip as Element);
    const card = document.querySelector(".rm-chip-card");
    expect(card?.querySelectorAll(".rm-accept li")).toHaveLength(5);
    expect(card?.querySelector(".rm-chip-card-more")?.textContent).toBe("+2 more on the board");
  });

  it("still names a shipped item, with nowhere on the board to go", async () => {
    board.items = [ticket({ status: "done" })];
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} />);

    const chip = (await screen.findByText("Show the ticket in the workspace")).closest(".rm-chip");
    expect(chip?.tagName).toBe("SPAN");
  });

  it("shows no chip for an agent no item names", async () => {
    board.items = [ticket({})];
    render(<WorkspaceHeader agent={agent("etna", "Ad hoc work")} />);
    await settle();

    expect(screen.getByText("Ad hoc work")).not.toBeNull();
    expect(document.querySelector(".rm-chip")).toBeNull();
  });
});
