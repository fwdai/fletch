// @vitest-environment happy-dom
// The sidebar over every host: This Mac's projects with the work of each
// paired host that runs in one of them, the projects only a paired host has
// after them, a chip on every row that runs on a paired host and on nothing
// else, and one selection for the window that puts its row's host on screen.
// Within a project, the workspaces led by where their work stands, one line
// each with the rest on a details card, in the order the arrow keys step
// through them.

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
// The details card's brand icon is a fetched SVG, which has nothing to say here.
vi.mock("@/components/ProviderIcon", () => ({ ProviderIcon: () => null }));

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
/** Where a row's work stands, as its glyph names it. */
const glyphOf = (row: Element) =>
  row.querySelector(".work-glyph")?.getAttribute("aria-label") ?? null;
/** Hover a row's glyph and hand back the details card it opens. */
function detailsOf(row: Element) {
  const glyph = row.querySelector(".ag-glyph");
  if (!glyph) throw new Error("no glyph");
  fireEvent.mouseEnter(glyph);
  const card = document.querySelector<HTMLElement>(".ag-details-pop");
  if (!card) throw new Error("no details card");
  return card;
}
/** A details card's facts, label to value. */
const factsOf = (card: Element) =>
  Object.fromEntries(
    [...card.querySelectorAll(".st-row")].map((r) => [
      r.querySelector(".st-k")?.textContent,
      r.querySelector(".st-v")?.textContent,
    ]),
  );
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
    expect(glyphOf(row)).toBe("Working");
    expect(row.querySelector(".ag-title.shimmer")).not.toBeNull();
    expect(row.querySelector("[aria-label='Stop']")).not.toBeNull();
    expect(row.querySelector("[aria-label='Archive']")).toBeNull();

    // The row leaves the front of the group for the rest: a new element.
    act(() => hostStore("studio").setState({ turnStartedAt: {} }));
    row = rowTitled("Atlas work");
    expect(glyphOf(row)).toBe("Idle");
    expect(row.querySelector(".ag-title.shimmer")).toBeNull();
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
    // The code is the title's hover text and a fact on the details card.
    expect(title?.textContent).toBe("Show the ticket in the workspace");
    expect(title?.getAttribute("title")).toBe("FLT-7 Show the ticket in the workspace");
    expect(title?.classList).not.toContain("ag-name-draft");
    expect(chipOf(bound as Element)).toBeNull();
    expect(screen.queryByText("Mine")).toBeNull();

    for (const name of ["Ad hoc", "Theirs", "Atlas work"]) {
      const row = rowTitled(name);
      expect(row.querySelector(".ag-title")?.textContent).toBe(name);
      expect(row.querySelector(".ag-title")?.classList).toContain("ag-name-draft");
    }
    // The queue is building the item with it and its turn is over, so it is
    // the user's move; the other rows keep the sidebar's order, newest first.
    expect(glyphOf(bound as Element)).toBe("Needs you");
    expect(factsOf(detailsOf(bound as Element)).Item).toBe("FLT-7");
    const fletch = document.querySelector(".proj[data-repo-path='/w/fletch']");
    const titles = [...(fletch?.querySelectorAll(".ag-title") ?? [])].map((el) => el.textContent);
    expect(titles).toEqual(["Show the ticket in the workspace", "Theirs", "Ad hoc"]);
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

describe("Sidebar work order", () => {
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

  it("leads each project with what needs the user, then what is ready, then what is working", () => {
    triage();
    render(<Sidebar />);

    expect(titles()).toEqual(["Finished", "Open PR", "Busy", "Fresh", "Landed", "Quiet"]);
    // The state is each row's glyph; no heading stands between the rows.
    expect(rows().map(glyphOf)).toEqual([
      "Needs you",
      "Ready to check",
      "Working",
      "Idle",
      "Shipped",
      "Idle",
    ]);
    const fletch = document.querySelector(".proj[data-repo-path='/w/fletch'] .agents");
    expect([...(fletch?.children ?? [])].every((el) => el.matches(".agent.one-line"))).toBe(true);
  });

  it("opens the details card from the keyboard, as the glyph's description", () => {
    triage();
    render(<Sidebar />);

    const glyph = rowTitled("Open PR").querySelector<HTMLElement>("button.ag-glyph");
    if (!glyph) throw new Error("no glyph button");
    expect(glyph.getAttribute("aria-label")).toBe("Ready to check: details of Open PR");
    expect(glyph.getAttribute("aria-expanded")).toBe("false");

    // Tabbed to, the card opens and is what the glyph is described by.
    fireEvent.focus(glyph);
    const card = document.querySelector<HTMLElement>(".ag-details-pop");
    expect(card?.getAttribute("role")).toBe("tooltip");
    expect(glyph.getAttribute("aria-expanded")).toBe("true");
    expect(glyph.getAttribute("aria-describedby")).toBe(card?.id);
    expect(factsOf(card as Element)).toMatchObject({ Codename: "a2", "Pull request": "#1" });

    // Escape puts it away without leaving the row; so does moving on.
    fireEvent.keyDown(glyph, { key: "Escape" });
    expect(document.querySelector(".ag-details-pop")).toBeNull();
    fireEvent.blur(glyph);
    fireEvent.focus(glyph);
    expect(document.querySelector(".ag-details-pop")).not.toBeNull();
    fireEvent.blur(glyph);
    expect(document.querySelector(".ag-details-pop")).toBeNull();

    // Focus a click put there does not hold the card open after the pointer leaves.
    fireEvent.mouseEnter(glyph);
    fireEvent.mouseDown(glyph);
    fireEvent.focus(glyph);
    fireEvent.mouseLeave(glyph);
    expect(document.querySelector(".ag-details-pop")).toBeNull();
  });

  it("puts one line on the row, and the rest on the glyph's details card", () => {
    triage();
    useAppStore.setState({
      gitShortstats: { a2: { additions: 3, deletions: 1, file_count: 2 } },
      runs: {
        a2: {
          phase: "running",
          port: 5173,
          guest_port: null,
          ports: [],
          last_error: null,
          revision: null,
        },
      },
    });
    render(<Sidebar />);

    const row = rowTitled("Open PR");
    // Glyph, title, age; no byline, no rail.
    expect(row.querySelector(".agent-sub")).toBeNull();
    expect(row.querySelector(".ag-rail")).toBeNull();
    expect(row.querySelector(".ag-badge")).toBeNull();
    expect(row.querySelector(".ag-meta .ag-quiet")?.textContent).toMatch(/\dm/);
    // The hover action is still there.
    expect(row.querySelector("[aria-label='Archive']")).not.toBeNull();

    const card = detailsOf(row);
    expect(card.querySelector(".ws-pop-iso-title")?.textContent).toBe("Ready to check");
    expect(factsOf(card)).toMatchObject({
      Codename: "a2",
      Branch: "feat/a2",
      "Pull request": "#1",
      Changes: "+3 −1",
      "Dev server": ":5173",
      Launched: expect.any(String),
      Context: expect.any(String),
    });
    fireEvent.mouseLeave(row.querySelector(".ag-glyph") as Element);
    expect(document.querySelector(".ag-details-pop")).toBeNull();

    // Why a row needs the user is the first thing its card says.
    const finished = detailsOf(rowTitled("Finished"));
    expect(finished.querySelector(".ws-pop-iso-title")?.textContent).toBe("Needs you");
    expect(finished.querySelector(".ws-pop-iso-hint")?.textContent).toBe("New results to review");
  });

  it("keeps a spawn's step and a failure on the row", () => {
    useAppStore.setState({
      workspace: workspace(
        [project("/w/fletch", "p1")],
        [
          { ...agent("s1", "p1", "/w/fletch", "Spawning", minutesAgo(1)), status: "spawning" },
          { ...agent("e1", "p1", "/w/fletch", "Broken", minutesAgo(2)), status: "error" },
        ],
      ),
      spawnStage: { s1: { stage: "cloning", detail: null } },
    });
    render(<Sidebar />);

    expect(rowTitled("Spawning").querySelector(".ag-stage")?.textContent).toBe(
      "Cloning repository…",
    );
    expect(glyphOf(rowTitled("Spawning"))).toBe("Working");
    const broken = rowTitled("Broken");
    expect(glyphOf(broken)).toBe("Needs you");
    expect(broken.querySelector(".ag-badge.err")?.textContent).toBe("error");
    // Both lead the group: the failure first, as it is the user's.
    expect(titles()).toEqual(["Broken", "Spawning"]);
  });

  it("steps through the rows in the order they show, the selected one holding its place", () => {
    triage();
    render(<Sidebar />);

    // Opening the finished turn marks it seen, which makes it idle: its glyph
    // says so, but the row stays where it was, the same focused element, until
    // the selection moves.
    act(() => {
      rowTitled("Finished").focus();
      rowTitled("Finished").click();
    });
    expect(selected()).toBe("a3");
    expect(glyphOf(rowTitled("Finished"))).toBe("Idle");
    expect(titles()[0]).toBe("Finished");
    expect(document.activeElement).toBe(rowTitled("Finished"));

    press("ArrowDown");
    expect(selected()).toBe("a2");
    expect(document.activeElement).toBe(rowTitled("Open PR"));
    // Let go, it joins the rest in the list's order.
    expect(titles()).toEqual(["Open PR", "Busy", "Fresh", "Finished", "Landed", "Quiet"]);

    for (const [id, title] of [
      ["a4", "Busy"],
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
    expect(selected()).toBe("a2");

    // The window-wide shortcut steps the same rows, wrapping at the ends.
    act(() => stepSelection(-1));
    expect(selected()).toBe("a6");
    act(() => stepSelection(1));
    expect(selected()).toBe("a2");
    act(() => stepSelection(1));
    expect(selected()).toBe("a4");
  });

  it("folds the rest only: a row that leads the group is never folded away, however old", () => {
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

    expect(glyphOf(rowTitled("Theirs"))).toBe("Needs you");
    expect(glyphOf(rowTitled("Mine"))).toBe("Idle");
    expect(glyphOf(rowTitled("Atlas work"))).toBe("Idle");
    expect(titles()).toEqual(["Theirs", "Mine", "Atlas work"]);
  });
});
