// @vitest-environment happy-dom
// The workspace header of an agent stamped on a roadmap item names the item
// and jumps to it, its why and checklist a hover away; an agent no item names
// has a header like any other. The item is resolved once for the pane (see
// Workspace) and handed in.

import { beforeEach, describe, expect, it, vi } from "vitest";

vi.mock("@tauri-apps/api/core", () => ({ invoke: () => Promise.resolve(undefined) }));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import type { AgentRecord, ProjectRef, RoadmapItem, Workspace } from "@/api";
import { useAppStore } from "@/store";
import { fireEvent, render, screen } from "@/test/render";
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
  it("names the item the agent is working and jumps to it on the board", () => {
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} item={ticket({})} />);

    const chip = screen.getByText("Show the ticket in the workspace").closest(".rm-chip");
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

  it("previews a long ticket's first criteria and counts the rest", () => {
    const item = ticket({ accept: ["a", "b", "c", "d", "e", "f", "g"] });
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} item={item} />);

    const chip = screen.getByText("Show the ticket in the workspace").closest(".rm-chip");
    fireEvent.mouseEnter(chip as Element);
    const card = document.querySelector(".rm-chip-card");
    expect(card?.querySelectorAll(".rm-accept li")).toHaveLength(5);
    expect(card?.querySelector(".rm-chip-card-more")?.textContent).toBe("+2 more on the board");
  });

  it("still names a shipped item, with nowhere on the board to go", () => {
    const item = ticket({ status: "done" });
    render(<WorkspaceHeader agent={agent("fuji", "Wire the header")} item={item} />);

    const chip = screen.getByText("Show the ticket in the workspace").closest(".rm-chip");
    expect(chip?.tagName).toBe("SPAN");
  });

  it("shows no chip for an agent no item names", () => {
    render(<WorkspaceHeader agent={agent("etna", "Ad hoc work")} item={null} />);

    expect(screen.getByText("Ad hoc work")).not.toBeNull();
    expect(document.querySelector(".rm-chip")).toBeNull();
  });

  it("over the work page, carries the state and names the item by its code alone", () => {
    render(
      <WorkspaceHeader
        agent={agent("fuji", "Wire the header")}
        item={ticket({})}
        state="ready"
        compactChip
      />,
    );

    expect(document.querySelector(".work-state")?.textContent).toBe("Ready to check");
    const chip = document.querySelector(".rm-chip");
    expect(chip?.textContent).toBe("FLT-7");
    // The jump to the board, and the card with the title, stay with the code.
    fireEvent.mouseEnter(chip as Element);
    expect(document.querySelector(".rm-chip-card-h")?.textContent).toContain(
      "Show the ticket in the workspace",
    );
    fireEvent.click(chip as Element);
    expect(useAppStore.getState().roadmapFocusCode).toBe("FLT-7");
  });
});
