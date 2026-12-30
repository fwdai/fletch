// @vitest-environment happy-dom
// The Code tab carries git: folded, one line that stands for the ladder and
// the next action under the code; unfolded, the lanes and the ladder in the
// code's place. "git" is a view of that tab — what the shortcut, the palette
// and the title bar's git popover ask for — not a tab of its own.

import { beforeEach, describe, expect, it, vi } from "vitest";

// The panel asks the host for the app's state when the store has none.
const { runState } = vi.hoisted(() => ({ runState: vi.fn() }));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api: { ...actual.api, runState } };
});

import type { AgentRecord, GitState, PrState } from "@/api";
import { useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { checkoutKey, gitScopeKey } from "@/store/git";
import type { AppState } from "@/store/types";
import { act, fireEvent, render, screen } from "@/test/render";
import { RightPanel } from "./index";

// The code views fetch diffs and files, which have nothing to say here.
vi.mock("./Code/Changes", () => ({ Changes: () => <div>the changes</div> }));
vi.mock("@/components/RightPanel/FilePanel", () => ({
  FilePanel: ({
    openPath,
    onOpenPath,
  }: {
    openPath: string | null;
    onOpenPath: (path: string | null) => void;
  }) =>
    openPath ? (
      <button type="button" onClick={() => onOpenPath(null)}>
        editing {openPath}
      </button>
    ) : (
      <button type="button" onClick={() => onOpenPath("a.ts")}>
        the files
      </button>
    ),
}));
// The Preview panel is a terminal over the project's process.
vi.mock("./RunPanel", () => ({ RunPanel: () => <div>the preview</div> }));
// Nor has the content of a diff: only which file one is open on.
vi.mock("./Code/DiffView", () => ({
  extOf: () => "ts",
  useFileDiff: () => ({ hunks: [{}], error: null, loaded: true }),
  DiffPane: () => null,
}));
vi.mock("./Code/Changes/useFreshLines", () => ({ useFreshLines: () => new Set() }));

const agent: AgentRecord = {
  id: "a1",
  project_id: "p1",
  name: "moravia",
  provider: "claude",
  repos: [{ repo_path: "/repos/acme", subdir: "" }],
  task: "",
  status: "idle",
  created_at: "2026-11-19T00:00:00Z",
};

const git: GitState = {
  branch: "feat/dock",
  parent_branch: "main",
  ahead: 0,
  behind: 0,
  unpushed: 0,
  files: [{ path: "a.ts", kind: "modified", staged: false, additions: 1, deletions: 0 }],
  additions: 1,
  deletions: 0,
  has_origin: true,
};

beforeEach(() => {
  // The host has not answered about the app, unless a test says what it says.
  runState.mockReset().mockReturnValue(new Promise(() => {}));
  // The Code panel remembers its mode per machine.
  localStorage.clear();
  useAppStore.setState(useAppStore.getInitialState(), true);
  useAppStore.setState({ gitStates: { a1: git } });
});

const twoRepos: AgentRecord = {
  ...agent,
  repos: [
    { repo_path: "/repos/acme", subdir: "acme" },
    { repo_path: "/repos/api", subdir: "api" },
  ],
};

const tabs = () => screen.getAllByRole("button").filter((b) => b.className.includes("r-tab"));
const tab = (label: string) =>
  tabs().find((t) => t.textContent?.startsWith(label)) as HTMLButtonElement;
const dock = () => screen.getByRole("button", { name: /^Show git details/ });

describe("RightPanel · git inside the Code tab", () => {
  it("has no Git tab, and counts the changed files on Code", () => {
    render(<RightPanel agent={agent} />);
    expect(tabs().map((t) => t.textContent)).toEqual(["Preview", "Code1"]);
  });

  it("folds git to one line and the next action under the code", () => {
    render(<RightPanel agent={agent} />);
    expect(screen.getByText("the changes")).toBeTruthy();
    const dock = screen.getByRole("button", { name: /^Show git details/ });
    expect(dock.textContent).toBe("Changes1 file");
    expect(screen.queryByText("feat/dock")).toBeNull();
    expect(document.querySelector(".git-foot .git-act")).toBeTruthy();
  });

  it("unfolds git in the code's place, and folds it back", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(screen.getByRole("button", { name: /^Show git details/ }));
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("git");
    expect(screen.getByText("feat/dock")).toBeTruthy();
    expect(screen.queryByText("the changes")).toBeNull();
    expect(tab("Code").className).toContain("active");

    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("code");
    expect(screen.getByText("the changes")).toBeTruthy();
  });

  it("opens unfolded for whoever asks for the git view", () => {
    useAppStore.getState().setRightPanelTab("a1", "git");
    render(<RightPanel agent={agent} />);
    expect(screen.getByRole("button", { name: "Hide git details" })).toBeTruthy();
    expect(screen.getByText("feat/dock")).toBeTruthy();
  });

  it("leaves git unfolded on a click of the tab already shown", () => {
    useAppStore.getState().setRightPanelTab("a1", "git");
    render(<RightPanel agent={agent} />);
    fireEvent.click(tab("Code"));
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("git");
  });

  it("names the repo and branch the folded actions apply to in a multi-repo workspace", () => {
    useAppStore.setState({
      gitStates: { a1: git, [checkoutKey("a1", "api")]: { ...git, branch: "feat/api" } },
    });
    render(<RightPanel agent={twoRepos} />);
    expect(dock().querySelector(".gd-target")?.textContent).toBe("acme · feat/dock");

    fireEvent.click(dock());
    fireEvent.click(screen.getByRole("radio", { name: /feat\/api/ }));
    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    expect(dock().querySelector(".gd-target")?.textContent).toBe("api · feat/api");
    expect(dock().getAttribute("aria-label")).toBe("Show git details for api · feat/api");
  });

  it("names no lane on the folded line when the workspace has only one", () => {
    render(<RightPanel agent={agent} />);
    expect(document.querySelector(".git-dock .gd-target")).toBeNull();
    expect(dock().getAttribute("aria-label")).toBe("Show git details");
  });

  it("names the PR a folded Switch will check out, and checks out that one", () => {
    const pr = (number: number, branch: string): PrState => ({
      number,
      url: `https://x/${number}`,
      state: "open",
      title: `pr ${number}`,
      mergeable: "mergeable",
      branch,
    });
    const checkoutPr = vi.fn(async () => true);
    useAppStore.setState({
      checkoutPr,
      // A clean tree: one with uncommitted work is not switched away from.
      gitStates: { a1: { ...git, files: [], additions: 0 } },
      prStates: { a1: pr(7, "feat/dock") },
      prSets: {
        a1: [
          { state: pr(9, "feat/other"), checks: null },
          { state: pr(7, "feat/dock"), checks: null },
        ],
      },
    });
    render(<RightPanel agent={agent} />);
    expect(dock().querySelector(".gd-target")?.textContent).toBe("#7");

    fireEvent.click(dock());
    fireEvent.click(screen.getByRole("radio", { name: /feat\/other/ }));
    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    expect(dock().querySelector(".gd-target")?.textContent).toBe("#9");

    fireEvent.click(screen.getByRole("button", { name: "Switch to this PR" }));
    expect(checkoutPr).toHaveBeenCalledWith("a1", 9, undefined);
  });

  it("counts a secondary checkout's changed files on the Code tab", () => {
    useAppStore.setState({
      gitStates: { a1: { ...git, files: [] }, [checkoutKey("a1", "api")]: git },
    });
    render(<RightPanel agent={twoRepos} />);
    expect(tabs().map((t) => t.textContent)).toEqual(["Preview", "Code1"]);
  });

  it("keeps [ and ] from a diff left open in folded git", () => {
    useAppStore.setState({
      gitStates: {
        a1: {
          ...git,
          files: [...git.files, { ...git.files[0], path: "b.ts" }],
        },
      },
    });
    render(<RightPanel agent={agent} />);
    const openOn = () => document.querySelector(".git-body .fp-crumb-file")?.textContent;
    const press = (key: string) => fireEvent.keyDown(window, { key });

    fireEvent.click(screen.getByRole("button", { name: /^Show git details/ }));
    fireEvent.click(screen.getByTitle("a.ts"));
    expect(openOn()).toBe("a.ts");
    press("]");
    expect(openOn()).toBe("b.ts");
    press("[");
    expect(openOn()).toBe("a.ts");

    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    press("]");
    expect(openOn()).toBe("a.ts");
  });
});

describe("RightPanel · the editor and git actions are never on screen together", () => {
  const actions = () => document.querySelector(".git-foot") as HTMLElement;
  const explore = () => fireEvent.click(screen.getByRole("tab", { name: "Explore" }));

  it("offers the folded actions under the changes and under the file tree", () => {
    render(<RightPanel agent={agent} />);
    expect(actions().hidden).toBe(false);
    explore();
    expect(screen.getByText("the files")).toBeTruthy();
    expect(actions().hidden).toBe(false);
  });

  it("shows the line alone while a file is open in the editor", () => {
    render(<RightPanel agent={agent} />);
    explore();
    fireEvent.click(screen.getByText("the files"));
    expect(screen.getByText("editing a.ts")).toBeTruthy();
    expect(actions().hidden).toBe(true);
    expect(dock().getAttribute("aria-label")).toBe("Show git details and actions");

    // Closing the file brings them back.
    fireEvent.click(screen.getByText("editing a.ts"));
    expect(actions().hidden).toBe(false);
  });

  it("closes the editor on the way to the actions", () => {
    render(<RightPanel agent={agent} />);
    explore();
    fireEvent.click(screen.getByText("the files"));
    fireEvent.click(dock());
    expect(screen.queryByText("editing a.ts")).toBeNull();
    expect(actions().hidden).toBe(false);

    // Back to the code: the file is open again, and the actions step aside.
    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    expect(screen.getByText("editing a.ts")).toBeTruthy();
    expect(actions().hidden).toBe(true);
  });
});

describe("RightPanel · git actions wait for the editor's last write", () => {
  const saves = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");
  const main = () => document.querySelector(".git-foot .gsa-main") as HTMLButtonElement;

  it("reads as busy and runs nothing while a write is on its way, then acts", () => {
    const delegateAction = vi.fn(async () => {});
    useAppStore.setState({
      delegateAction,
      github: { authenticated: true } as AppState["github"],
      editorSaves: { [saves]: 1 },
    });
    render(<RightPanel agent={agent} />);
    expect(main().textContent).toContain("Saving your edits…");
    expect(main().disabled).toBe(true);
    fireEvent.click(main());
    expect(delegateAction).not.toHaveBeenCalled();

    act(() => useAppStore.setState({ editorSaves: {} }));
    expect(main().textContent).not.toContain("Saving your edits…");
    expect(main().disabled).toBe(false);
    fireEvent.click(main());
    expect(delegateAction).toHaveBeenCalledTimes(1);
  });

  it("does not wait on another workspace's writes", () => {
    useAppStore.setState({ editorSaves: { [gitScopeKey(LOCAL_ENVIRONMENT_ID, "a2")]: 1 } });
    render(<RightPanel agent={agent} />);
    expect(main().textContent).not.toContain("Saving your edits…");
  });
});

describe("RightPanel · Preview comes first", () => {
  const names = () => tabs().map((t) => t.textContent?.replace(/\d+$/, ""));
  const active = () => tabs().find((t) => t.className.includes("active"))?.textContent;
  const running: AppState["runs"][string] = {
    phase: "running",
    last_error: null,
    port: 5173,
    guest_port: null,
    ports: [],
    revision: null,
  };

  it("lists Preview before Code", () => {
    render(<RightPanel agent={agent} />);
    expect(names()).toEqual(["Preview", "Code"]);
  });

  it("opens on Code while there is nothing in Preview yet", () => {
    render(<RightPanel agent={agent} />);
    expect(active()).toContain("Code");
    expect(screen.getByText("the changes")).toBeTruthy();
  });

  it("opens on Preview once the app is starting, up, or has run", () => {
    useAppStore.setState({ runs: { a1: running } });
    render(<RightPanel agent={agent} />);
    expect(active()).toContain("Preview");
    expect(screen.getByText("the preview")).toBeTruthy();
  });

  it("moves to Preview when the app starts, for someone who never picked a tab", () => {
    render(<RightPanel agent={agent} />);
    expect(active()).toContain("Code");
    act(() => useAppStore.setState({ runs: { a1: running } }));
    expect(active()).toContain("Preview");
  });

  it("leaves a file open in the editor where it is when the app comes up", () => {
    render(<RightPanel agent={agent} />);
    // Never a click on a tab: straight into the code, and a file.
    fireEvent.click(screen.getByRole("tab", { name: "Explore" }));
    fireEvent.click(screen.getByText("the files"));
    expect(screen.getByText("editing a.ts")).toBeTruthy();

    act(() => useAppStore.setState({ runs: { a1: running } }));
    expect(active()).toContain("Code");
    expect(screen.getByText("editing a.ts")).toBeTruthy();
  });

  it.each([
    ["a press", (el: Element) => fireEvent.pointerDown(el)],
    ["a key", (el: Element) => fireEvent.keyDown(el, { key: "j" })],
    ["a scroll", (el: Element) => fireEvent.wheel(el)],
  ])("counts %s in the panel as choosing the tab it is on", (_what, touch) => {
    render(<RightPanel agent={agent} />);
    touch(screen.getByText("the changes"));
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("code");
    act(() => useAppStore.setState({ runs: { a1: running } }));
    expect(active()).toContain("Code");
  });

  it("counts a click on the tab already shown as choosing it", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(tab("Code"));
    act(() => useAppStore.setState({ runs: { a1: running } }));
    expect(active()).toContain("Code");
  });

  it("keeps git unfolded through touching the panel", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(dock());
    fireEvent.pointerDown(screen.getByRole("button", { name: "Hide git details" }));
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("git");
  });

  it("stays on the tab someone picked, whatever the app does", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(tab("Preview"));
    fireEvent.click(tab("Code"));
    act(() => useAppStore.setState({ runs: { a1: running } }));
    expect(active()).toContain("Code");
  });

  it("has no Preview tab when it is switched off", () => {
    useAppStore.setState({
      features: { ...useAppStore.getState().features, preview: false },
    });
    render(<RightPanel agent={agent} />);
    expect(names()).toEqual(["Code"]);
  });
});

describe("RightPanel · an app the store has not heard of", () => {
  const active = () => tabs().find((t) => t.className.includes("active"))?.textContent;
  /** What the host says of the app, as `run_state` answers. */
  const snapshot = (phase: "idle" | "running" | "stopped") => ({
    phase,
    last_error: null,
    port: phase === "running" ? 5173 : null,
    guest_port: null,
    ports: [],
    revision: 4,
    log: [],
    log_seq: 0,
  });
  const settle = () => act(async () => {});

  it("asks the host once, and opens on Preview when the app is already up", async () => {
    runState.mockResolvedValue(snapshot("running"));
    render(<RightPanel agent={agent} />);
    expect(active()).toContain("Code");
    await settle();
    expect(runState).toHaveBeenCalledTimes(1);
    expect(runState).toHaveBeenCalledWith("a1");
    expect(active()).toContain("Preview");
    expect(tab("Preview").querySelector(".r-tab-live-dot")).toBeTruthy();
  });

  it("stays on Code when the host says nothing is running", async () => {
    runState.mockResolvedValue(snapshot("idle"));
    render(<RightPanel agent={agent} />);
    await settle();
    expect(active()).toContain("Code");
    // It knows now, and does not ask again.
    expect(runState).toHaveBeenCalledTimes(1);
  });

  it("keeps a tab chosen while the host was being asked", async () => {
    let answer = (_: ReturnType<typeof snapshot>) => {};
    runState.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve;
      }),
    );
    render(<RightPanel agent={agent} />);
    fireEvent.click(tab("Code"));
    await act(async () => answer(snapshot("running")));
    expect(active()).toContain("Code");
    expect(tab("Preview").querySelector(".r-tab-live-dot")).toBeTruthy();
  });

  it("does not ask about an app it already knows of", async () => {
    useAppStore.setState({ runs: { a1: { ...snapshot("stopped"), revision: 2 } } });
    render(<RightPanel agent={agent} />);
    await settle();
    expect(runState).not.toHaveBeenCalled();
  });

  it("does not ask when there is no Preview to show it in", async () => {
    useAppStore.setState({
      features: { ...useAppStore.getState().features, preview: false },
    });
    render(<RightPanel agent={agent} />);
    await settle();
    expect(runState).not.toHaveBeenCalled();
  });

  it("opens as if nothing ran when the host cannot be asked", async () => {
    runState.mockRejectedValue(new Error("offline"));
    render(<RightPanel agent={agent} />);
    await settle();
    expect(active()).toContain("Code");
  });

  it("does not let a late answer undo what an event has since said", async () => {
    let answer = (_: ReturnType<typeof snapshot>) => {};
    runState.mockReturnValue(
      new Promise((resolve) => {
        answer = resolve;
      }),
    );
    render(<RightPanel agent={agent} />);
    // The app started after the question was asked: a newer revision.
    act(() => useAppStore.getState().applyRunState("a1", { ...snapshot("running"), revision: 9 }));
    await act(async () => answer({ ...snapshot("idle"), revision: 3 }));
    expect(useAppStore.getState().runs.a1.phase).toBe("running");
    expect(active()).toContain("Preview");
  });
});
