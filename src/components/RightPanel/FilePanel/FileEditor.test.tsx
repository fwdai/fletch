// @vitest-environment happy-dom
// The editor's buffer is a copy of a file that is not the editor's alone. What
// these pin down: a tree operation sees every edit or does not run, no save
// lands while one runs, no save ever overwrites a change the editor has not
// seen, and edits that could not be saved are still there when the file is
// opened again — the stash undone by a stale buffer, the commit that missed
// the last keystroke, the draft lost to a tab switch.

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
import { discardEditors, UnsavedEditsError, withEditorsSettled } from "@/store/openEditors";
import { act, fireEvent, render, screen } from "@/test/render";
import { FileEditor } from "./FileEditor";
import { FileViewer } from "./FileViewer";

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
const contents = (
  text: string,
  over: Partial<CheckoutFileContents> = {},
): CheckoutFileContents => ({
  text,
  lang: "ts",
  status: "M",
  chg_add: [],
  chg_mod: [],
  binary: false,
  too_large: false,
  ...over,
});
/** What a read answers, beyond the text: set to make the file binary, deleted… */
let onDisk: Partial<CheckoutFileContents> = {};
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
  // No document outlives its test.
  discardEditors("a1");
  disk = "one\n";
  onDisk = {};
  onReload.mockReset();
  readCheckoutFile.mockReset().mockImplementation(async () => contents(disk, onDisk));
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
    expect(useAppStore.getState().lastError).toContain("a.ts are kept but not saved");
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

describe("FileEditor · a save that cannot be made stops the tree operation", () => {
  const commit = vi.fn(async () => {});
  beforeEach(() => void commit.mockClear());

  it("does not commit when the write is refused", async () => {
    open();
    writeCheckoutFile.mockRejectedValue(new Error("disk full"));
    type("one\nmine\n");
    await act(async () => {
      await expect(withEditorsSettled("a1", commit)).rejects.toBeInstanceOf(UnsavedEditsError);
    });
    expect(commit).not.toHaveBeenCalled();
  });

  it("does not commit over a conflict, standing or found by that very save", async () => {
    open();
    disk = "theirs\n";
    type("one\nmine\n");
    await act(async () => {
      await expect(withEditorsSettled("a1", commit)).rejects.toThrow("conflict with a change");
    });
    await act(async () => {
      await expect(withEditorsSettled("a1", commit)).rejects.toThrow("conflict with a change");
    });
    expect(commit).not.toHaveBeenCalled();

    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    await act(() => withEditorsSettled("a1", commit));
    expect(commit).toHaveBeenCalledTimes(1);
  });
});

describe("FileEditor · closing it", () => {
  it("keeps its parting save in a commit's way: type, close, commit at once", async () => {
    const { unmount } = open();
    // The read before the parting save is slow.
    let answer = () => {};
    readCheckoutFile.mockImplementationOnce(
      () =>
        new Promise((resolve) => {
          answer = () => resolve(contents(disk));
        }),
    );
    type("one\ntwo\n");
    unmount();

    let committed: string | null = null;
    const commit = withEditorsSettled("a1", async () => {
      committed = disk;
    });
    await pass();
    expect(committed).toBeNull();
    answer();
    await act(() => commit);
    expect(committed).toBe("one\ntwo\n");
  });

  it("keeps a conflicted draft for the file's next opening", async () => {
    const first = open();
    type("one\nmine\n");
    disk = "theirs\n";
    await pass(600);
    expect(screen.getByRole("alert")).toBeTruthy();
    first.unmount();
    await pass();

    // Git opened and closed again: a new editor over the same path, loaded
    // from what disk holds now.
    open();
    await pass();
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(disk).toBe("theirs\n");
  });

  it("keeps the draft when the conflict is only found by the parting save", async () => {
    const first = open();
    disk = "theirs\n";
    type("one\nmine\n");
    first.unmount();
    await pass();
    expect(disk).toBe("theirs\n");

    open();
    await pass();
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("retries edits a failed save left behind when the file is opened again", async () => {
    const first = open();
    writeCheckoutFile.mockRejectedValueOnce(new Error("offline"));
    type("one\nmine\n");
    first.unmount();
    await pass();
    expect(disk).toBe("one\n");
    expect(useAppStore.getState().lastError).toContain("could not be saved");

    open();
    expect(box().value).toBe("one\nmine\n");
    await pass(600);
    expect(disk).toBe("one\nmine\n");
  });

  it("starts from disk again once a draft was discarded", async () => {
    const first = open();
    type("one\nmine\n");
    disk = "theirs\n";
    await pass(600);
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    first.unmount();
    await pass();

    open();
    expect(box().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});

describe("FileEditor · what is on disk is more than its text", () => {
  /** The tree moved; the editor hears of it. */
  const hear = () => act(() => useAppStore.setState({ gitStates: { a1: git("moved") } }));

  it("does not autosave over a file that became binary, though both read as empty", async () => {
    disk = "";
    open();
    onDisk = { binary: true };
    type("typed\n");
    await pass(600);
    expect(written()).toEqual([]);
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("hands a clean buffer over a file that became binary or oversized to the loader", async () => {
    disk = "";
    open();
    onDisk = { too_large: true };
    hear();
    await pass();
    expect(onReload).toHaveBeenCalledTimes(1);
    expect(written()).toEqual([]);
  });

  it("does not undo a deletion whose base text matches the buffer", async () => {
    open();
    // Deleted on disk: the host answers with the base text, which is the same.
    onDisk = { status: "D" };
    type("one\nmine\n");
    await pass(600);
    expect(written()).toEqual([]);
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("shows a deletion to a clean buffer instead of the file it had", async () => {
    open();
    onDisk = { status: "D" };
    hear();
    await pass();
    expect(screen.getByText("Deleted by the agent. Edits here re-create the file.")).toBeTruthy();
    expect(written()).toEqual([]);
  });

  it("still re-creates a deleted file when the user edits it knowing so", async () => {
    onDisk = { status: "D" };
    render(
      <FileEditor
        agent={agent}
        path="a.ts"
        name="a.ts"
        dir=""
        file={contents(disk, onDisk)}
        diffBase="head"
        onBack={() => {}}
        onReload={onReload}
      />,
    );
    type("one\nagain\n");
    await pass(600);
    expect(written()).toEqual(["one\nagain\n"]);
  });
});

describe("FileEditor · Revert is not a way round a conflict", () => {
  const revertButton = () => screen.queryByTitle("Discard edits, restore the agent's version");

  it("offers no Revert while a conflict stands", async () => {
    open();
    type("one\nmine\n");
    disk = "theirs\n";
    await pass(600);
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(revertButton()).toBeNull();
  });

  it("does not write the old text over a change it had not yet heard of", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    disk = "theirs\n";
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    expect(disk).toBe("theirs\n");
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(useAppStore.getState().lastError).toBeNull();
  });
});

describe("FileViewer · a draft is the file until a side is picked", () => {
  const view = () =>
    render(<FileViewer agent={agent} path="a.ts" diffBase="head" onBack={() => {}} />);

  it("shows the kept edits at once on returning, whatever disk holds now", async () => {
    const first = view();
    await pass();
    type("one\nmine\n");
    disk = "theirs\n";
    await pass(600);
    first.unmount();
    await pass();

    // Disk has since become something no editor would open.
    onDisk = { binary: true };
    view();
    expect(box().value).toBe("one\nmine\n");
    await pass();
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(screen.queryByText("This is a binary file.")).toBeNull();
  });

  it("shows disk again once the draft is given up", async () => {
    view();
    await pass();
    type("one\nmine\n");
    disk = "theirs\n";
    await pass(600);
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    await pass();
    expect(box().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });
});
