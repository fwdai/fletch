// @vitest-environment happy-dom
// The editor's buffer is a copy of a file that is not the editor's alone. What
// these pin down: a tree operation sees every edit, no save lands while one
// runs, and no save ever overwrites a change the editor has not seen — the
// stash undone by a stale buffer, the commit that missed the last keystroke.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { readCheckoutFile, writeCheckoutFile } = vi.hoisted(() => ({
  readCheckoutFile: vi.fn(),
  writeCheckoutFile: vi.fn(),
}));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api: { readCheckoutFile, writeCheckoutFile } };
});
// Highlighting and the diff view have nothing to say about saving.
vi.mock("@/components/RightPanel/Code/DiffView", () => ({ FileDiff: () => null }));
vi.mock("@/util/highlight", () => ({ highlightToHtml: (s: string) => s }));

import type { AgentRecord, CheckoutFileContents, GitState } from "@/api";
import { useAppStore } from "@/store";
import { withEditorsSettled } from "@/store/openEditors";
import { act, fireEvent, render, screen } from "@/test/render";
import { FileEditor } from "./FileEditor";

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

/** The file as the checkout holds it; the api mocks read and write this. */
let disk = "";
const contents = (text: string): CheckoutFileContents => ({
  text,
  lang: "ts",
  status: "M",
  chg_add: [],
  chg_mod: [],
  binary: false,
  too_large: false,
});
const git = (head_sha: string): GitState => ({
  branch: "feat",
  parent_branch: "main",
  ahead: 0,
  behind: 0,
  unpushed: 0,
  files: [],
  additions: 0,
  deletions: 0,
  has_origin: true,
  head_sha,
});

const onReload = vi.fn();
function open() {
  return render(
    <FileEditor
      agent={agent}
      path="a.ts"
      name="a.ts"
      dir=""
      file={contents(disk)}
      diffBase="head"
      onBack={() => {}}
      onReload={onReload}
    />,
  );
}
const box = () => document.querySelector("textarea") as HTMLTextAreaElement;
const type = (text: string) => fireEvent.change(box(), { target: { value: text } });
/** Let timers and the promises behind them run. */
const pass = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
const written = () => writeCheckoutFile.mock.calls.map((c) => c[2]);

beforeEach(() => {
  vi.useFakeTimers();
  useAppStore.setState(useAppStore.getInitialState(), true);
  useAppStore.setState({ gitStates: { a1: git("sha1") } });
  disk = "one\n";
  onReload.mockReset();
  readCheckoutFile.mockReset().mockImplementation(async () => contents(disk));
  writeCheckoutFile.mockReset().mockImplementation(async (_a: string, _p: string, text: string) => {
    disk = text;
  });
});
afterEach(() => vi.useRealTimers());

describe("FileEditor · saving", () => {
  it("saves a beat after typing stops", async () => {
    open();
    type("one\ntwo\n");
    await pass(599);
    expect(written()).toEqual([]);
    await pass(1);
    expect(written()).toEqual(["one\ntwo\n"]);
  });

  it("saves an edit still waiting on its beat when the editor closes", async () => {
    const { unmount } = open();
    type("one\ntwo\n");
    unmount();
    await pass();
    expect(disk).toBe("one\ntwo\n");
  });
});

describe("FileEditor · a tree operation", () => {
  it("has the edit still waiting on its beat before it runs: a commit misses nothing", async () => {
    open();
    type("one\ntwo\n");
    let committed = "";
    await act(() =>
      withEditorsSettled("a1", async () => {
        committed = disk;
      }),
    );
    expect(committed).toBe("one\ntwo\n");
  });

  it("takes the file as a stash leaves it, so typing after never brings the stashed text back", async () => {
    open();
    type("one\nmine\n");
    await act(() =>
      withEditorsSettled("a1", async () => {
        disk = "base\n";
      }),
    );
    await pass();
    expect(box().value).toBe("base\n");

    type("base\nmore\n");
    await pass(600);
    expect(written()).toEqual(["one\nmine\n", "base\nmore\n"]);
    expect(disk).toBe("base\nmore\n");
  });

  it("writes nothing while it runs, and nothing after over what it changed", async () => {
    open();
    let finish = () => {};
    const op = withEditorsSettled(
      "a1",
      () =>
        new Promise<void>((resolve) => {
          finish = () => {
            disk = "base\n";
            resolve();
          };
        }),
    );
    await pass();
    type("one\ntyped during\n");
    await pass(600);
    expect(written()).toEqual([]);

    finish();
    await act(() => op);
    await pass();
    expect(written()).toEqual([]);
    expect(disk).toBe("base\n");
    expect(screen.getByRole("alert").textContent).toContain("changed on disk");
  });
});

describe("FileEditor · the file moving under it", () => {
  /** The agent, or anything else outside the editor, rewrites the file. */
  const moveTree = (text: string) => {
    disk = text;
    useAppStore.setState({ gitStates: { a1: git(`sha-${text}`) } });
  };

  it("follows the file when the buffer has no edits of its own", async () => {
    open();
    act(() => moveTree("theirs\n"));
    await pass();
    expect(box().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(written()).toEqual([]);
  });

  it("never saves over a change it has not seen, even before it hears of it", async () => {
    open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    expect(written()).toEqual([]);
    expect(disk).toBe("theirs\n");
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("keeps edits of its own and stops saving until a side is picked", async () => {
    open();
    type("one\nmine\n");
    act(() => moveTree("theirs\n"));
    await pass(600);
    expect(box().value).toBe("one\nmine\n");
    expect(written()).toEqual([]);

    type("one\nmine too\n");
    await pass(600);
    expect(written()).toEqual([]);

    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\nmine too\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reloads from disk on request, dropping the buffer", async () => {
    const { unmount } = open();
    type("one\nmine\n");
    act(() => moveTree("theirs\n"));
    await pass(600);
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(onReload).toHaveBeenCalledTimes(1);
    unmount();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toBeNull();
  });

  it("says so, and writes nothing, when it closes on edits it could not save", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    unmount();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toContain("a.ts were not saved");
  });

  it("hands a file it can no longer edit back to the loader", async () => {
    open();
    readCheckoutFile.mockRejectedValue(new Error("gone"));
    act(() => useAppStore.setState({ gitStates: { a1: git("sha2") } }));
    await pass();
    expect(onReload).toHaveBeenCalledTimes(1);
  });

  it("leaves the buffer alone when its own save is what moved the tree", async () => {
    open();
    type("one\ntwo\n");
    await pass(600);
    act(() => useAppStore.setState({ gitStates: { a1: git("sha2") } }));
    await pass();
    expect(box().value).toBe("one\ntwo\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("FileEditor · the user's own overwrite", () => {
  /** Hold the next write open, to type while it is in flight. */
  function slowWrite() {
    let land = () => {};
    writeCheckoutFile.mockImplementationOnce(
      (_a: string, _p: string, text: string) =>
        new Promise<void>((resolve) => {
          land = () => {
            disk = text;
            resolve();
          };
        }),
    );
    return () => land();
  }

  it("keeps what is typed while Keep mine is writing, and saves it", async () => {
    open();
    disk = "theirs\n";
    type("mine\n");
    await pass(600);
    expect(screen.getByRole("alert")).toBeTruthy();

    const land = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    type("mine\nand more\n");
    land();
    await pass();
    expect(box().value).toBe("mine\nand more\n");
    expect(disk).toBe("mine\n");
    expect(screen.queryByRole("alert")).toBeNull();

    await pass(600);
    expect(disk).toBe("mine\nand more\n");
  });

  it("writes everything typed during the conflict when Keep mine is picked", async () => {
    open();
    disk = "theirs\n";
    type("mine\n");
    await pass(600);
    type("mine\nlater\n");
    await pass(600);
    expect(written()).toEqual([]);
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("mine\nlater\n");
  });

  it("reverts to the agent's version", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    fireEvent.click(screen.getByTitle("Discard edits, restore the agent's version"));
    await pass();
    expect(box().value).toBe("one\n");
    expect(disk).toBe("one\n");
  });

  it("keeps what is typed while a revert is writing", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    const land = slowWrite();
    fireEvent.click(screen.getByTitle("Discard edits, restore the agent's version"));
    await pass();
    type("one\nmine\nstill typing\n");
    land();
    await pass();
    expect(box().value).toBe("one\nmine\nstill typing\n");
    await pass(600);
    expect(disk).toBe("one\nmine\nstill typing\n");
  });
});
