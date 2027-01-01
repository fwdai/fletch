// @vitest-environment happy-dom
// The Code tab carries git: folded, one line that stands for the ladder and
// the next action under the code; unfolded, the lanes and the ladder in the
// code's place. "git" is a view of that tab — what the shortcut, the palette
// and the title bar's git popover ask for — not a tab of its own.

import { beforeEach, describe, expect, it, vi } from "vitest";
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
const dock = () => screen.getByRole("button", { name: /^Show git details/ });

describe("RightPanel · git inside the Code tab", () => {
  it("has no Git tab, and counts the changed files on Code", () => {
    render(<RightPanel agent={agent} />);
    expect(tabs().map((t) => t.textContent)).toEqual(["Code1", "Preview"]);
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
    expect(tabs()[0].className).toContain("active");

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
    fireEvent.click(tabs()[0]);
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
    expect(tabs().map((t) => t.textContent)).toEqual(["Code1", "Preview"]);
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
      checkoutWrites: { [saves]: 1 },
    });
    render(<RightPanel agent={agent} />);
    expect(main().textContent).toContain("Saving your changes…");
    expect(main().disabled).toBe(true);
    fireEvent.click(main());
    expect(delegateAction).not.toHaveBeenCalled();

    act(() => useAppStore.setState({ checkoutWrites: {} }));
    expect(main().textContent).not.toContain("Saving your changes…");
    expect(main().disabled).toBe(false);
    fireEvent.click(main());
    expect(delegateAction).toHaveBeenCalledTimes(1);
  });

  it("holds a review's start too, which reads the tree, and leaves Stop alone", () => {
    const startReview = vi.fn(async () => {});
    const stopReview = vi.fn(async () => {});
    useAppStore.setState({
      startReview,
      stopReview,
      customAgents: [{ id: "ca-1", name: "Reviewer" }] as AppState["customAgents"],
      checkoutWrites: { [saves]: 1 },
    });
    useAppStore.getState().setRightPanelTab("a1", "git");
    render(<RightPanel agent={agent} />);
    const onRow = () => document.querySelector(".rg-review-act") as HTMLButtonElement;

    expect(onRow().textContent).toBe("Review");
    fireEvent.click(onRow());
    expect(startReview).not.toHaveBeenCalled();

    act(() => useAppStore.setState({ checkoutWrites: {} }));
    fireEvent.click(onRow());
    expect(startReview).toHaveBeenCalledTimes(1);

    // A review already reading the checkout can still be stopped mid-save.
    act(() =>
      useAppStore.setState({
        reviews: { a1: { agent_id: "a1", phase: "reviewing" } } as unknown as AppState["reviews"],
        checkoutWrites: { [saves]: 1 },
      }),
    );
    expect(onRow().textContent).toBe("Stop");
    fireEvent.click(onRow());
    expect(stopReview).toHaveBeenCalledTimes(1);
  });

  it("does not wait on another workspace's writes", () => {
    useAppStore.setState({ checkoutWrites: { [gitScopeKey(LOCAL_ENVIRONMENT_ID, "a2")]: 1 } });
    render(<RightPanel agent={agent} />);
    expect(main().textContent).not.toContain("Saving your changes…");
  });
});

describe("RightPanel · the Run tab is called Preview, and is there by default", () => {
  const names = () => tabs().map((t) => t.textContent?.replace(/\d+$/, ""));

  it("lists Preview after Code, and opens on Code as before", () => {
    render(<RightPanel agent={agent} />);
    expect(names()).toEqual(["Code", "Preview"]);
    expect(tabs()[0].className).toContain("active");
    expect(screen.getByText("the changes")).toBeTruthy();
  });

  it("shows the project's app when its tab is picked", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(tabs()[1]);
    expect(screen.getByText("the preview")).toBeTruthy();
    expect(useAppStore.getState().rightPanelTabs.a1).toBe("run");
  });

  it("has no Preview tab when it is switched off", () => {
    useAppStore.setState({
      features: { ...useAppStore.getState().features, preview: false },
    });
    render(<RightPanel agent={agent} />);
    expect(names()).toEqual(["Code"]);
  });
});
