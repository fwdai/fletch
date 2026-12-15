// @vitest-environment happy-dom
// The sidebar over every host: This Mac's projects with the work of each
// paired host that runs in one of them, the projects only a paired host has
// after them, a chip on every row that runs on a paired host and on nothing
// else, and one selection for the window that puts its row's host on screen.
// Within a project, the workspaces by where their work stands, in the order
// the arrow keys step through them.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

// This Mac's engine answers the sidebar's reads — its workflow runs with none,
// a project's roadmap with whatever `board` holds for it — and its event
// streams with nothing.
const board = vi.hoisted(() => ({ items: [] as RoadmapItem[] }));
vi.mock("@tauri-apps/api/core", () => ({
  invoke: (op: string, args?: { projectId?: string }) =>
    Promise.resolve(
      op === "wf_list_runs"
        ? []
        : op === "roadmap_list_items"
          ? board.items.filter((i) => i.project_id === args?.projectId)
          : undefined,
    ),
}));
vi.mock("@tauri-apps/api/event", () => ({ listen: () => Promise.resolve(() => {}) }));

import type { AgentRecord, ProjectRef, RoadmapItem, Workspace } from "@/api";
import type { Transport } from "@/api/transport";
import { hostStore, stopHost, useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { act, fireEvent, render, screen } from "@/test/render";
import { Sidebar } from ".";
import { stepSelection } from "./rowNav";

const project = (path: string, project_id: string, name = path.split("/").pop() ?? path) =>
  ({ path, name, project_id, label: null }) as ProjectRef;

const agent = (id: string, project_id: string, repo: string, task: string, created_at: string) =>
  ({
    id,
    project_id,
    name: id,
    provider: "claude",
    repos: [{ repo_path: repo, subdir: "", branch: `feat/${id}` }],
    task,
    status: "idle",
    created_at,
  }) as AgentRecord;

/** `a` with a pull request bound to its checkout, in `pr_state`. */
const withPr = (a: AgentRecord, pr_state: string) =>
  ({ ...a, repos: [{ ...a.repos[0], pr_number: 1, pr_state }] }) as AgentRecord;

/** Recent enough that no row folds away behind "N older". */
const minutesAgo = (n: number) => new Date(Date.now() - n * 60_000).toISOString();

const workspace = (projects: ProjectRef[], agents: AgentRecord[]) =>
  ({ repos: projects.map((p) => p.path), projects, agents }) as Workspace;

/** A paired host that answers every read with nothing. */
const quietHost: Transport = {
  call: <T,>(op: string) =>
    Promise.resolve((op === "wf_list_runs" || op === "roadmap_list_items" ? [] : undefined) as T),
  on: () => Promise.resolve(() => {}),
};

function pair(id: string, name: string, ws: Workspace) {
  useAppStore.getState().upsertEnvironment({
    id,
    name,
    kind: "remote",
    connection: "connected",
    transport: quietHost,
  });
  hostStore(id).setState({ workspace: ws });
}

/** This Mac's `fletch`, with one workspace on it. */
function thisMac() {
  useAppStore.setState({
    workspace: workspace(
      [project("/w/fletch", "p1"), project("/w/relay", "p2")],
      [agent("fuji", "p1", "/w/fletch", "Mine", minutesAgo(1))],
    ),
  });
}

/** The studio has its own copy of `fletch` (same id, another path) with a
 *  workspace that has this Mac's one's id, and a project this Mac has not. */
function studio() {
  pair(
    "studio",
    "Studio",
    workspace(
      [project("/srv/fletch", "p1"), project("/srv/atlas", "p9", "Atlas")],
      [
        agent("fuji", "p1", "/srv/fletch", "Theirs", minutesAgo(2)),
        agent("etna", "p9", "/srv/atlas", "Atlas work", minutesAgo(3)),
      ],
    ),
  );
}

const rows = () => [...document.querySelectorAll<HTMLElement>(".agent[role='button']")];
const rowTitled = (title: string) => {
  const row = screen.getByText(title).closest<HTMLElement>(".agent");
  if (!row) throw new Error(`no row ${title}`);
  return row;
};
const titles = () => rows().map((r) => r.querySelector(".ag-title")?.textContent);
/** The label of the work-state section a row is in, or null for the rest. */
const sectionOf = (row: Element) =>
  row.closest(".agents-sec")?.querySelector(".agents-sec-h")?.firstChild?.textContent ?? null;
const groupLabels = () =>
  [...document.querySelectorAll(".proj .pname")].map((el) => el.textContent);
const chipOf = (el: Element) => el.querySelector(".host-chip")?.textContent ?? null;

/** A row on This Mac's `fletch` board, stamped with `agent_id`. */
const ticket = (code: string, title: string, agent_id: string): RoadmapItem => {
  const row: Partial<RoadmapItem> = {
    id: code,
    project_id: "p1",
    code,
    title,
    why: "",
    status: "active",
    accept: [],
    agent_id,
    created_at: 0,
  };
  return row as RoadmapItem;
};

beforeEach(() => {
  board.items = [];
  useAppStore.setState(useAppStore.getInitialState(), true);
  Element.prototype.scrollIntoView ??= () => {};
});

afterEach(async () => {
  await stopHost("studio");
  useAppStore.getState().removeEnvironment("studio");
});

describe("Sidebar", () => {
  it("with no paired host, lists This Mac's projects and rows, with no chip anywhere", () => {
    thisMac();
    render(<Sidebar />);

    expect(groupLabels()).toEqual(["fletch", "relay"]);
    expect(rows().map((r) => r.querySelector(".ag-title")?.textContent)).toEqual(["Mine"]);
    expect(document.querySelectorAll(".host-chip")).toHaveLength(0);
    // Every group is still a drop target for the manual order.
    expect(document.querySelectorAll(".proj[data-repo-path]")).toHaveLength(2);
  });

  it("reads a turn the host opened, still idle, as working, as the chat does", () => {
    studio();
    hostStore("studio").setState({ turnStartedAt: { etna: Date.now() } });
    render(<Sidebar />);

    let row = rowTitled("Atlas work");
    expect(row.querySelector(".ag-rail.run")).not.toBeNull();
    expect(row.querySelector(".ag-loader")).not.toBeNull();
    expect(row.querySelector("[aria-label='Stop']")).not.toBeNull();
    expect(row.querySelector("[aria-label='Archive']")).toBeNull();

    // The row leaves the Working section for the rest: a new element.
    act(() => hostStore("studio").setState({ turnStartedAt: {} }));
    row = rowTitled("Atlas work");
    expect(row.querySelector(".ag-rail.idle")).not.toBeNull();
    expect(row.querySelector(".ag-loader")).toBeNull();
    expect(row.querySelector("[aria-label='Archive']")).not.toBeNull();
  });

  it("merges a paired host's work into This Mac's project of the same id, with a chip", () => {
    thisMac();
    studio();
    render(<Sidebar />);

    // This Mac's projects first, then the one only the studio has.
    expect(groupLabels()).toEqual(["fletch", "relay", "Atlas"]);
    // Two hosts' `fuji` are two rows of one project, newest first.
    const fletch = document.querySelector(".proj[data-repo-path='/w/fletch']");
    const titles = [...(fletch?.querySelectorAll(".ag-title") ?? [])].map((el) => el.textContent);
    expect(titles).toEqual(["Mine", "Theirs"]);
    expect(chipOf(rowTitled("Mine"))).toBeNull();
    expect(chipOf(rowTitled("Theirs"))).toBe("Studio");
    expect(chipOf(rowTitled("Atlas work"))).toBe("Studio");

    // A project only the studio has says so on its header; This Mac's don't.
    const headers = [...document.querySelectorAll(".proj-h")];
    expect(headers.map(chipOf)).toEqual([null, null, "Studio"]);
    // …and is no drop target: the manual order is This Mac's.
    expect(document.querySelectorAll(".proj[data-repo-path]")).toHaveLength(2);
  });

  it("selecting a paired host's row puts that host on screen and selects in its scope", () => {
    thisMac();
    studio();
    useAppStore.getState().selectAgent("fuji");
    render(<Sidebar />);
    expect(rowTitled("Mine").classList).toContain("active");

    fireEvent.click(rowTitled("Theirs"));

    expect(useAppStore.getState().activeEnvironmentId).toBe("studio");
    expect(hostStore("studio").getState().selectedAgentId).toBe("fuji");
    // This Mac keeps its own selection, which is simply not on screen.
    expect(useAppStore.getState().selectedAgentId).toBe("fuji");
    // One row is the selection: the same id on This Mac is not it.
    expect(rowTitled("Theirs").classList).toContain("active");
    expect(rowTitled("Mine").classList).not.toContain("active");
  });

  it("steps through the merged rows across hosts, each step selecting on its host", () => {
    thisMac();
    studio();
    render(<Sidebar />);

    fireEvent.click(rowTitled("Mine"));
    expect(useAppStore.getState().activeEnvironmentId).toBe(LOCAL_ENVIRONMENT_ID);

    act(() => stepSelection(1));
    expect(useAppStore.getState().activeEnvironmentId).toBe("studio");
    expect(hostStore("studio").getState().selectedAgentId).toBe("fuji");

    act(() => stepSelection(1));
    expect(hostStore("studio").getState().selectedAgentId).toBe("etna");
    expect(rowTitled("Atlas work").classList).toContain("active");

    // And round to the top, back on This Mac.
    act(() => stepSelection(1));
    expect(useAppStore.getState().activeEnvironmentId).toBe(LOCAL_ENVIRONMENT_ID);
    expect(rowTitled("Mine").classList).toContain("active");
  });

  it("names an agent working a roadmap item by the item, and leaves every other row as it was", async () => {
    board.items = [ticket("FLT-7", "Show the ticket in the workspace", "fuji")];
    useAppStore.setState({
      workspace: workspace(
        [project("/w/fletch", "p1")],
        [
          agent("fuji", "p1", "/w/fletch", "Mine", minutesAgo(1)),
          agent("vesuvius", "p1", "/w/fletch", "Ad hoc", minutesAgo(4)),
        ],
      ),
    });
    // The studio's `fuji` shares the id but not the board: This Mac's board
    // stamps This Mac's workspace.
    studio();
    render(<Sidebar />);

    const bound = (await screen.findByText("Show the ticket in the workspace")).closest(".agent");
    const title = bound?.querySelector(".ag-title");
    expect(title?.querySelector(".ag-code")?.textContent).toBe("FLT-7");
    expect(title?.getAttribute("title")).toBe("FLT-7 Show the ticket in the workspace");
    expect(title?.classList).not.toContain("ag-name-draft");
    expect(chipOf(bound as Element)).toBeNull();
    expect(screen.queryByText("Mine")).toBeNull();

    for (const name of ["Ad hoc", "Theirs", "Atlas work"]) {
      const row = rowTitled(name);
      expect(row.querySelector(".ag-code")).toBeNull();
      expect(row.querySelector(".ag-title")?.textContent).toBe(name);
      expect(row.querySelector(".ag-title")?.classList).toContain("ag-name-draft");
    }
    // The queue is building the item with it and its turn is over, so it is
    // the user's move; the other rows keep the sidebar's order, newest first.
    expect(sectionOf(bound as Element)).toBe("Needs you");
    const fletch = document.querySelector(".proj[data-repo-path='/w/fletch']");
    const titles = [...(fletch?.querySelectorAll(".ag-title") ?? [])].map((el) => el.textContent);
    expect(titles).toEqual(["FLT-7Show the ticket in the workspace", "Theirs", "Ad hoc"]);
  });

  it("keeps an offline host's last-known rows, its chip saying so", () => {
    thisMac();
    studio();
    useAppStore.getState().setEnvironmentConnection("studio", "disconnected", undefined, false);
    render(<Sidebar />);

    const chip = rowTitled("Theirs").querySelector(".host-chip");
    expect(chip?.textContent).toBe("Studio");
    expect(chip?.getAttribute("data-tip")).toBe("Runs on Studio · offline");
    expect(chip?.classList).toContain("inactive");
    expect(chip?.querySelector(".env-dot")?.getAttribute("data-state")).toBe("inactive");
  });
});

describe("Sidebar sections", () => {
  /** `fletch` with a workspace in every state, newest first, and `relay` with
   *  one idle one. */
  function triage() {
    useAppStore.setState({
      workspace: workspace(
        [project("/w/fletch", "p1"), project("/w/relay", "p2")],
        [
          agent("a1", "p1", "/w/fletch", "Fresh", minutesAgo(1)),
          withPr(agent("a2", "p1", "/w/fletch", "Open PR", minutesAgo(2)), "open"),
          agent("a3", "p1", "/w/fletch", "Finished", minutesAgo(3)),
          { ...agent("a4", "p1", "/w/fletch", "Busy", minutesAgo(4)), status: "running" },
          withPr(agent("a5", "p1", "/w/fletch", "Landed", minutesAgo(5)), "merged"),
          agent("a6", "p2", "/w/relay", "Quiet", minutesAgo(6)),
        ],
      ),
      unseenResults: { a3: true },
    });
  }

  const press = (key: string) => fireEvent.keyDown(document.activeElement as HTMLElement, { key });
  const selected = () => useAppStore.getState().selectedAgentId;

  it("lists what needs the user, what is working and what is ready first, each under its label", () => {
    triage();
    render(<Sidebar />);

    expect(titles()).toEqual(["Finished", "Busy", "Open PR", "Fresh", "Landed", "Quiet"]);
    expect([...document.querySelectorAll(".agents-sec-h")].map((h) => h.textContent)).toEqual([
      "Needs you1",
      "Working1",
      "Ready to check1",
    ]);
    // Shipped and idle are the unlabelled rest, in the list's order.
    expect(sectionOf(rowTitled("Fresh"))).toBeNull();
    expect(sectionOf(rowTitled("Landed"))).toBeNull();
    // A project with nothing to act on has no labels at all.
    expect(document.querySelector(".proj[data-repo-path='/w/relay'] .agents-sec")).toBeNull();
  });

  it("steps through the rows in the order they show, the selected one holding its place", () => {
    triage();
    render(<Sidebar />);

    // Opening the finished turn marks it seen, which makes it idle; it stays
    // in its section, the same focused element, until the selection moves.
    act(() => {
      rowTitled("Finished").focus();
      rowTitled("Finished").click();
    });
    expect(selected()).toBe("a3");
    expect(sectionOf(rowTitled("Finished"))).toBe("Needs you");
    expect(document.activeElement).toBe(rowTitled("Finished"));

    press("ArrowDown");
    expect(selected()).toBe("a4");
    expect(document.activeElement).toBe(rowTitled("Busy"));
    // Let go, it joins the rest in the list's order.
    expect(titles()).toEqual(["Busy", "Open PR", "Fresh", "Finished", "Landed", "Quiet"]);
    expect(sectionOf(rowTitled("Finished"))).toBeNull();

    for (const [id, title] of [
      ["a2", "Open PR"],
      ["a1", "Fresh"],
      ["a3", "Finished"],
      ["a5", "Landed"],
    ]) {
      press("ArrowDown");
      expect(selected()).toBe(id);
      expect(document.activeElement).toBe(rowTitled(title));
    }
    press("ArrowUp");
    expect(selected()).toBe("a3");
    press("Home");
    expect(selected()).toBe("a4");

    // The window-wide shortcut steps the same rows, wrapping at the ends.
    act(() => stepSelection(-1));
    expect(selected()).toBe("a6");
    act(() => stepSelection(1));
    expect(selected()).toBe("a4");
    act(() => stepSelection(1));
    expect(selected()).toBe("a2");
  });

  it("folds the rest only: a row in a section is never folded away, however old", () => {
    const daysAgo = (n: number) => new Date(Date.now() - n * 86_400_000).toISOString();
    useAppStore.setState({
      workspace: workspace(
        [project("/w/fletch", "p1")],
        [
          agent("new", "p1", "/w/fletch", "Recent", minutesAgo(1)),
          agent("o1", "p1", "/w/fletch", "Old 1", daysAgo(20)),
          agent("o2", "p1", "/w/fletch", "Asked long ago", daysAgo(21)),
          agent("o3", "p1", "/w/fletch", "Old 3", daysAgo(22)),
          agent("o4", "p1", "/w/fletch", "Old 4", daysAgo(23)),
        ],
      ),
      unseenResults: { o2: true },
    });
    render(<Sidebar />);

    expect(titles()).toEqual(["Asked long ago", "Recent"]);
    fireEvent.click(screen.getByText("3 older"));
    expect(titles()).toEqual(["Asked long ago", "Recent", "Old 1", "Old 3", "Old 4"]);
  });

  it("reads each row's state on the host it runs on", () => {
    thisMac();
    studio();
    // The studio's `fuji` finished a turn nobody has read; This Mac's did not.
    hostStore("studio").setState({ unseenResults: { fuji: true } });
    render(<Sidebar />);

    expect(sectionOf(rowTitled("Theirs"))).toBe("Needs you");
    expect(sectionOf(rowTitled("Mine"))).toBeNull();
    expect(sectionOf(rowTitled("Atlas work"))).toBeNull();
    expect(titles()).toEqual(["Theirs", "Mine", "Atlas work"]);
  });
});
