// @vitest-environment happy-dom
// The Code panel and git never change a checkout at the same time. Here with
// the real explorer and editor: a change made in the explorer holds the git
// action clicked next, and a file folded back to mid-action opens only once
// the action is over, on what the action left.

import { beforeEach, describe, expect, it, vi } from "vitest";

/** This Mac's engine: the ops the explorer and the editor call, each a mock a
 *  test can hold open; every other op answers nothing. */
const { ops } = vi.hoisted(() => ({
  ops: {
    listCheckoutTree: vi.fn(),
    readCheckoutFile: vi.fn(),
    renameCheckoutPath: vi.fn(),
    writeCheckoutFile: vi.fn(),
  } as Record<string, ReturnType<typeof vi.fn>>,
}));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  const api = new Proxy(ops, {
    get: (known, op) => known[String(op)] ?? (() => Promise.resolve(undefined)),
  });
  return { ...actual, api };
});
// Diffs and highlighting have nothing to say about who writes when.
vi.mock("./Changes", () => ({ Changes: () => <div>the changes</div> }));
vi.mock("./DiffView", () => ({
  extOf: () => "ts",
  useFileDiff: () => ({ hunks: [{}], error: null, loaded: true }),
  DiffPane: () => null,
  FileDiff: () => null,
}));
vi.mock("./Changes/useFreshLines", () => ({ useFreshLines: () => new Set() }));
vi.mock("@/util/highlight", () => ({ highlightToHtml: (s: string) => s }));

import type { AgentRecord, CheckoutFileContents, GitState } from "@/api";
import { useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { gitScopeKey } from "@/store/git";
import type { AppState } from "@/store/types";
import { act, fireEvent, render, screen } from "@/test/render";
import { RightPanel } from "../index";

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
const contents = (text: string): CheckoutFileContents => ({
  text,
  lang: "ts",
  status: "M",
  chg_add: [],
  chg_mod: [],
  binary: false,
  too_large: false,
});

/** A promise the test settles by hand. */
const deferred = <T,>() => {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
};
/** Let what was awaited land, and what it renders. */
const settle = () => act(async () => {});
const explore = async () => {
  fireEvent.click(screen.getByRole("tab", { name: "Explore" }));
  await settle();
};
/** The explorer's row for `name`: the git line below the code names files too. */
const inTree = (name: string) => {
  const row = [...document.querySelectorAll(".code-panel-body *")].find(
    (el) => el.children.length === 0 && el.textContent === name,
  );
  if (!row) throw new Error(`no ${name} in the explorer`);
  return row;
};
const primary = () => document.querySelector(".git-foot .gsa-main") as HTMLButtonElement;
/** The file editor's own field: unfolded git has a commit message field too. */
const editor = () => document.querySelector<HTMLTextAreaElement>(".code-panel-body textarea");
const editorText = () => editor()?.value;

beforeEach(() => {
  localStorage.clear();
  useAppStore.setState(useAppStore.getInitialState(), true);
  useAppStore.setState({
    gitStates: { a1: git },
    github: { authenticated: true } as AppState["github"],
  });
  for (const op of Object.values(ops)) op.mockReset();
  ops.listCheckoutTree.mockResolvedValue([{ path: "a.ts", status: "M" }]);
  ops.writeCheckoutFile.mockResolvedValue(undefined);
});

describe("Code panel · a change made in the explorer holds the git action clicked next", () => {
  it("does not dispatch the action a click lands on as it blurs a rename", async () => {
    const delegateAction = vi.fn(async () => {});
    useAppStore.setState({ delegateAction });
    const rename = deferred<void>();
    ops.renameCheckoutPath.mockReturnValue(rename.promise);
    render(<RightPanel agent={agent} />);
    await explore();

    fireEvent.contextMenu(inTree("a.ts"));
    fireEvent.click(screen.getByText("Rename…"));
    const input = document.querySelector(".fp-name-input") as HTMLInputElement;
    fireEvent.change(input, { target: { value: "b.ts" } });

    // One click on the footer: the input blurs, which sends the rename, and
    // the click then lands on the action.
    fireEvent.blur(input);
    fireEvent.click(primary());
    expect(ops.renameCheckoutPath).toHaveBeenCalledWith("a1", "a.ts", "b.ts");
    expect(delegateAction).not.toHaveBeenCalled();
    expect(primary().disabled).toBe(true);
    expect(primary().textContent).toContain("Saving your changes…");

    // The rename landed: the same click now acts.
    rename.resolve();
    await settle();
    expect(primary().disabled).toBe(false);
    fireEvent.click(primary());
    expect(delegateAction).toHaveBeenCalledTimes(1);
  });
});

describe("Code panel · the explorer changes nothing while a git action runs", () => {
  const rename = (to: string) => {
    fireEvent.contextMenu(inTree("a.ts"));
    fireEvent.click(screen.getByText("Rename…"));
    const input = document.querySelector(".fp-name-input") as HTMLInputElement;
    fireEvent.change(input, { target: { value: to } });
    fireEvent.blur(input);
  };

  it("refuses a rename made under a stash, and makes it on a fresh attempt once it is over", async () => {
    ops.renameCheckoutPath.mockResolvedValue(undefined);
    render(<RightPanel agent={agent} />);
    await explore();
    // A stash started from the folded footer is still running.
    const stash = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");
    act(() => useAppStore.setState({ gitBusy: { [stash]: "Stashing…" } }));

    rename("b.ts");
    await settle();
    expect(ops.renameCheckoutPath).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain(
      "Git is working on this checkout (Stashing…). Try again when it is done.",
    );
    // Nothing was sent and nothing waits to be: the edit is over.
    expect(document.querySelector(".fp-name-input")).toBeNull();
    expect(useAppStore.getState().checkoutWrites).toEqual({});

    act(() => useAppStore.setState({ gitBusy: {} }));
    await settle();
    expect(ops.renameCheckoutPath).not.toHaveBeenCalled();

    rename("b.ts");
    await settle();
    expect(ops.renameCheckoutPath).toHaveBeenCalledTimes(1);
    expect(ops.renameCheckoutPath).toHaveBeenCalledWith("a1", "a.ts", "b.ts");
  });

  it("refuses a delete and a duplicate the same way", async () => {
    ops.deleteCheckoutPath = vi.fn().mockResolvedValue(undefined);
    ops.copyCheckoutFile = vi.fn().mockResolvedValue(undefined);
    render(<RightPanel agent={agent} />);
    await explore();
    const busy = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");
    act(() => useAppStore.setState({ gitBusy: { [busy]: "Switching branch…" } }));

    fireEvent.contextMenu(inTree("a.ts"));
    fireEvent.click(screen.getByText("Duplicate"));
    await settle();
    fireEvent.contextMenu(inTree("a.ts"));
    fireEvent.click(screen.getByText("Delete"));
    fireEvent.click(screen.getByText("Confirm Delete?"));
    await settle();

    expect(ops.copyCheckoutFile).not.toHaveBeenCalled();
    expect(ops.deleteCheckoutPath).not.toHaveBeenCalled();
    expect(screen.getByRole("alert").textContent).toContain("Switching branch…");
  });
});

describe("Code panel · a file opens on a tree at rest", () => {
  const stash = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");

  /** Open a.ts in the editor, then unfold git, which closes it. */
  const openThenUnfold = async () => {
    ops.readCheckoutFile.mockResolvedValue(contents("edited\n"));
    render(<RightPanel agent={agent} />);
    await explore();
    fireEvent.click(inTree("a.ts"));
    await settle();
    expect(editorText()).toBe("edited\n");
    fireEvent.click(screen.getByRole("button", { name: /^Show git details/ }));
    expect(editor()).toBeNull();
    ops.readCheckoutFile.mockClear();
  };

  /** A stash begins on the checkout; the tree holds the file as it was until
   *  it lands. */
  const beginStash = () => {
    act(() => useAppStore.setState({ gitBusy: { [stash]: "Stashing…" } }));
    ops.readCheckoutFile.mockResolvedValue(contents("edited\n"));
  };
  const landStash = async () => {
    ops.readCheckoutFile.mockResolvedValue(contents("clean\n"));
    act(() => useAppStore.setState({ gitBusy: {} }));
    await settle();
  };

  it("waits out a stash the git view was folded on, then reads what it left", async () => {
    await openThenUnfold();
    beginStash();

    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    await settle();
    // The file is still the one to show, and is not read while the tree moves.
    expect(ops.readCheckoutFile).not.toHaveBeenCalled();
    expect(editor()).toBeNull();
    expect(screen.getByText("Loading…")).toBeTruthy();

    await landStash();
    expect(ops.readCheckoutFile).toHaveBeenCalledTimes(1);
    expect(editorText()).toBe("clean\n");
  });

  it("waits the same when the Code shortcut is what brings the file back", async () => {
    await openThenUnfold();
    beginStash();

    act(() => useAppStore.getState().setRightPanelTab("a1", "code"));
    await settle();
    expect(ops.readCheckoutFile).not.toHaveBeenCalled();
    expect(editor()).toBeNull();

    await landStash();
    expect(editorText()).toBe("clean\n");
  });

  it("opens at once when nothing is moving the tree", async () => {
    await openThenUnfold();
    ops.readCheckoutFile.mockResolvedValue(contents("edited\n"));
    fireEvent.click(screen.getByRole("button", { name: "Hide git details" }));
    await settle();
    expect(editorText()).toBe("edited\n");
  });
});
