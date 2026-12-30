// @vitest-environment happy-dom
// The Code tab carries git: folded, one line that stands for the ladder and
// the next action under the code; unfolded, the lanes and the ladder in the
// code's place. "git" is a view of that tab — what the shortcut, the palette
// and the title bar's git popover ask for — not a tab of its own.

import { beforeEach, describe, expect, it, vi } from "vitest";
import type { AgentRecord, GitState } from "@/api";
import { useAppStore } from "@/store";
import { checkoutKey } from "@/store/git";
import { fireEvent, render, screen } from "@/test/render";
import { RightPanel } from "./index";

// The code views fetch diffs and files, which have nothing to say here.
vi.mock("./Code/Changes", () => ({ Changes: () => <div>the changes</div> }));
vi.mock("@/components/RightPanel/FilePanel", () => ({ FilePanel: () => <div>the files</div> }));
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
  useAppStore.setState(useAppStore.getInitialState(), true);
  useAppStore.setState({ gitStates: { a1: git } });
});

const tabs = () => screen.getAllByRole("button").filter((b) => b.className.includes("r-tab"));

describe("RightPanel · git inside the Code tab", () => {
  it("has no Git tab, and counts the changed files on Code", () => {
    render(<RightPanel agent={agent} />);
    expect(tabs().map((t) => t.textContent)).toEqual(["Code1"]);
  });

  it("folds git to one line and the next action under the code", () => {
    render(<RightPanel agent={agent} />);
    expect(screen.getByText("the changes")).toBeTruthy();
    const dock = screen.getByRole("button", { name: "Show git details" });
    expect(dock.textContent).toBe("Changes1 file");
    expect(screen.queryByText("feat/dock")).toBeNull();
    expect(document.querySelector(".git-foot .git-act")).toBeTruthy();
  });

  it("unfolds git in the code's place, and folds it back", () => {
    render(<RightPanel agent={agent} />);
    fireEvent.click(screen.getByRole("button", { name: "Show git details" }));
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

  it("names the repo the folded actions apply to in a multi-repo workspace", () => {
    const two: AgentRecord = {
      ...agent,
      repos: [
        { repo_path: "/repos/acme", subdir: "acme" },
        { repo_path: "/repos/api", subdir: "api" },
      ],
    };
    useAppStore.setState({
      gitStates: { a1: git, [checkoutKey("a1", "api")]: { ...git, branch: "feat/api" } },
    });
    render(<RightPanel agent={two} />);
    const dock = () => screen.getByRole("button", { name: "Show git details" });
    expect(dock().querySelector(".gd-repo")?.textContent).toBe("acme");

    fireEvent.click(dock());
    fireEvent.click(screen.getByRole("radio", { name: /feat\/api/ }));
    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    expect(dock().querySelector(".gd-repo")?.textContent).toBe("api");
  });

  it("says no repo on the folded line of a single-repo workspace", () => {
    render(<RightPanel agent={agent} />);
    expect(document.querySelector(".git-dock .gd-repo")).toBeNull();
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

    fireEvent.click(screen.getByRole("button", { name: "Show git details" }));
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
