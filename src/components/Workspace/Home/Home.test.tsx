// @vitest-environment happy-dom
// Home with projects on a host that drives a roadmap: what each project has in
// its pipeline, and the doors to its board.

import { beforeEach, describe, expect, it, vi } from "vitest";

// This Mac's boards: Acme has work in its pipeline, Relay has none. Every
// other read answers nothing, and the event streams stay quiet.
const { boards } = vi.hoisted(() => ({
  boards: new Map<string, { status: string; hold_reason: string | null }[]>(),
}));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (op: string, args?: { projectId?: string }) =>
    Promise.resolve(
      op === "roadmap_list_items"
        ? (boards.get(args?.projectId ?? "") ?? []).map((r, i) => ({
            id: `${args?.projectId}-${i}`,
            project_id: args?.projectId,
            ...r,
          }))
        : undefined,
    ),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import type { ProjectRef, Workspace } from "@/api";
import { useAppStore } from "@/store";
import { fireEvent, render, screen } from "@/test/render";
import { Home } from ".";

const project = (path: string, project_id: string, name: string) =>
  ({ path, name, project_id, label: null }) as ProjectRef;

describe("Home", () => {
  beforeEach(() => {
    useAppStore.setState(useAppStore.getInitialState(), true);
    const projects = [project("/w/acme", "p1", "Acme"), project("/w/relay", "p2", "Relay")];
    useAppStore.setState({
      workspace: { repos: projects.map((p) => p.path), projects, agents: [] } as Workspace,
      lastRepoPath: "/w/relay",
    });
    boards.set("p1", [
      { status: "active", hold_reason: null },
      { status: "queued", hold_reason: null },
      { status: "queued", hold_reason: null },
      { status: "done", hold_reason: null },
    ]);
    boards.set("p2", [{ status: "open", hold_reason: null }]);
    // The counts render their final value at once rather than counting up.
    vi.stubGlobal("matchMedia", () => ({ matches: true }));
  });

  it("shows each project's pipeline and opens its board", async () => {
    render(<Home />);

    const row = (await screen.findByText("Acme")).closest("button") as HTMLElement;
    // An empty stage is left out, not shown as 0. Awaited: a count mounts at
    // 0 and takes its value in an effect.
    await vi.waitFor(() => expect(row.textContent).toMatch(/Acme1being built2queued$/));
    // Nothing in Relay's pipeline, so no row for it.
    expect(screen.queryAllByTitle("Open roadmap")).toHaveLength(1);

    fireEvent.click(row);
    const s = useAppStore.getState();
    expect(s.projectScreen).toEqual({ repoPath: "/w/acme", view: "roadmap" });
    expect(s.roadmapTab).toBe("board");
  });

  it("opens the New-agent target's board to plan with the PM", () => {
    render(<Home />);

    fireEvent.click(screen.getByText("Plan with the PM"));
    expect(useAppStore.getState().projectScreen).toEqual({ repoPath: "/w/relay", view: "roadmap" });
  });
});
