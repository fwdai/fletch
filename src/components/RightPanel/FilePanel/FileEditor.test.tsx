// @vitest-environment happy-dom
// The file under the editor is not the editor's alone: the agent and git
// write it too. What these pin down: a save names the text it expects to
// replace and never overwrites anything else; a change found that way stops
// saving until the user picks a side; and every write is counted in the
// store until it settles, so the Git panel can wait for it.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { writeCheckoutFile, readCheckoutFile } = vi.hoisted(() => ({
  writeCheckoutFile: vi.fn(),
  readCheckoutFile: vi.fn(),
}));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api: { writeCheckoutFile, readCheckoutFile } };
});
// Highlighting has nothing to say about saving; of the diff view, only which
// revision of the file it was asked to show.
vi.mock("@/components/RightPanel/Code/DiffView", () => ({
  FileDiff: ({ rev }: { rev?: string }) => <div data-testid="diff" data-rev={rev} />,
}));
vi.mock("@/util/highlight", () => ({ highlightToHtml: (s: string) => s }));

import type { AgentRecord, CheckoutFileContents, ExpectedOnDisk, WriteOutcome } from "@/api";
import { useAppStore } from "@/store";
import { editorDraftKey } from "@/store/editorDrafts";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { gitScopeKey } from "@/store/git";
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

/** The file as the checkout holds it, null when it is not there. The write
 *  mock is the host's guarded write over it: with `expected`, nothing is
 *  written unless the file is still that. */
let disk: string | null = "";
const guardedWrite = (
  _a: string,
  _p: string,
  text: string,
  expected?: ExpectedOnDisk,
): WriteOutcome => {
  const asExpected =
    expected === undefined ||
    (expected.kind === "missing" ? disk === null : disk === expected.text);
  if (!asExpected) return "changed";
  disk = text;
  return "written";
};
const text = (t: string): ExpectedOnDisk => ({ kind: "text", text: t });
/** Hold the next write open: it lands (or fails) when told to — at once, if
 *  it was told before the editor got round to starting it. */
function slowWrite() {
  let told: "land" | "fail" | null = null;
  let settle: (() => void) | null = null;
  writeCheckoutFile.mockImplementationOnce(
    (...args: Parameters<typeof guardedWrite>) =>
      new Promise<WriteOutcome>((resolve, reject) => {
        settle = () =>
          told === "land" ? resolve(guardedWrite(...args)) : reject(new Error("disk full"));
        if (told) settle();
      }),
  );
  const tell = (how: "land" | "fail") => () => {
    told = how;
    settle?.();
  };
  return { land: tell("land"), fail: tell("fail") };
}

const onReload = vi.fn();
const open = (file = contents(disk ?? "")) =>
  render(
    <FileEditor
      agent={agent}
      path="a.ts"
      name="a.ts"
      dir=""
      file={file}
      diffBase="head"
      onBack={() => {}}
      onReload={onReload}
    />,
  );
const box = () => document.querySelector("textarea") as HTMLTextAreaElement;
const type = (text: string) => fireEvent.change(box(), { target: { value: text } });
/** Let timers and the promises behind them run. */
const pass = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));
/** Each write as [text, expected]. */
const writes = () => writeCheckoutFile.mock.calls.map((c) => [c[2], c[3]]);
const pending = () =>
  useAppStore.getState().checkoutWrites[gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1")];
const revertButton = () => screen.queryByTitle("Discard edits, restore the agent's version");

beforeEach(() => {
  vi.useFakeTimers();
  useAppStore.setState(useAppStore.getInitialState(), true);
  disk = "one\n";
  onReload.mockReset();
  readCheckoutFile.mockReset().mockImplementation(async () => contents(disk ?? ""));
  writeCheckoutFile
    .mockReset()
    .mockImplementation(async (...args: Parameters<typeof guardedWrite>) => guardedWrite(...args));
});
afterEach(() => vi.useRealTimers());

describe("FileEditor · a save names what it expects to replace", () => {
  it("expects the text it loaded, then the text it last wrote", async () => {
    open();
    type("one\ntwo\n");
    await pass(600);
    type("one\ntwo\nthree\n");
    await pass(600);
    expect(writes()).toEqual([
      ["one\ntwo\n", text("one\n")],
      ["one\ntwo\nthree\n", text("one\ntwo\n")],
    ]);
    expect(disk).toBe("one\ntwo\nthree\n");
  });

  it("expects no file for one shown from its deleted contents, and re-creates it", async () => {
    disk = null;
    open(contents("one\n", { status: "D", missing: true }));
    type("one\nagain\n");
    await pass(600);
    expect(writes()).toEqual([["one\nagain\n", { kind: "missing" }]]);
    expect(disk).toBe("one\nagain\n");
  });

  it("does not bring back an empty file that was deleted", async () => {
    disk = "";
    open();
    disk = null;
    type("typed\n");
    await pass(600);
    expect(disk).toBeNull();
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("does not write over a deleted file that came back, even empty", async () => {
    disk = null;
    open(contents("one\n", { status: "D", missing: true }));
    disk = "";
    type("one\nagain\n");
    await pass(600);
    expect(disk).toBe("");
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("guards the save it makes on closing", async () => {
    const { unmount } = open();
    type("one\ntwo\n");
    unmount();
    await pass();
    expect(writes()).toEqual([["one\ntwo\n", text("one\n")]]);
  });
});

describe("FileEditor · the file changed on disk", () => {
  /** Type, then let the autosave find that the agent rewrote the file. */
  async function conflict() {
    const view = open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    return view;
  }

  it("does not overwrite it, says so, and stops saving", async () => {
    await conflict();
    expect(disk).toBe("theirs\n");
    expect(screen.getByRole("alert").textContent).toContain("changed on disk");
    expect(box().value).toBe("one\nmine\n");

    type("one\nmine too\n");
    await pass(600);
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);
    expect(disk).toBe("theirs\n");
  });

  it("Keep mine writes the buffer over it, unguarded, and saving resumes", async () => {
    await conflict();
    type("one\nmine too\n");
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(writes().at(-1)).toEqual(["one\nmine too\n", undefined]);
    expect(disk).toBe("one\nmine too\n");
    expect(screen.queryByRole("alert")).toBeNull();

    type("one\nmine too\nand on\n");
    await pass(600);
    expect(writes().at(-1)).toEqual(["one\nmine too\nand on\n", text("one\nmine too\n")]);
  });

  it("takes no typing while Keep mine is writing", async () => {
    await conflict();
    const write = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(box().readOnly).toBe(true);
    type("one\nmine\nand more\n");
    expect(box().value).toBe("one\nmine\n");

    write.land();
    await pass();
    expect(box().readOnly).toBe(false);
    expect(disk).toBe("one\nmine\n");
    type("one\nmine\nand more\n");
    await pass(600);
    expect(disk).toBe("one\nmine\nand more\n");
  });

  it("offers neither choice while one is being carried out", async () => {
    await conflict();
    const write = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    const reload = screen.getByRole("button", { name: "Reload" }) as HTMLButtonElement;
    const keep = screen.getByRole("button", { name: "Keep mine" }) as HTMLButtonElement;
    expect(reload.disabled).toBe(true);
    expect(keep.disabled).toBe(true);
    fireEvent.click(reload);
    expect(onReload).not.toHaveBeenCalled();
    write.land();
    await pass();
    expect(disk).toBe("one\nmine\n");
  });

  it("keeps the conflict, and the choices, when Keep mine fails", async () => {
    await conflict();
    const write = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    write.fail();
    await pass();
    expect(screen.getByRole("alert")).toBeTruthy();
    expect((screen.getByRole("button", { name: "Reload" }) as HTMLButtonElement).disabled).toBe(
      false,
    );
    expect(disk).toBe("theirs\n");
  });

  it("Reload asks for a fresh load and saves nothing of the buffer", async () => {
    const { unmount } = await conflict();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(onReload).toHaveBeenCalledTimes(1);
    unmount();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toBeNull();
  });

  it("shows the conflict, and both ways out, in the Diff view too", async () => {
    open();
    type("one\nmine\n");
    // To Diff before the autosave runs and finds the change.
    fireEvent.click(screen.getByTitle("Show what the agent changed"));
    disk = "theirs\n";
    await pass(600);
    expect(document.querySelector("textarea")).toBeNull();
    expect(screen.getByRole("alert").textContent).toContain("changed on disk");
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\nmine\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("offers no Revert while the conflict stands", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    expect(revertButton()).toBeTruthy();
    disk = "theirs\n";
    type("one\nmine again\n");
    await pass(600);
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(revertButton()).toBeNull();
  });

  it("Revert does not write the old text over a change it had not seen", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    disk = "theirs\n";
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    expect(disk).toBe("theirs\n");
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();
  });

  it("Revert still restores the agent's version when nothing else changed", async () => {
    open();
    type("one\nmine\n");
    await pass(600);
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    expect(disk).toBe("one\n");
    expect(box().value).toBe("one\n");
  });
});

describe("FileEditor · its writes never overlap", () => {
  it("expects what the save before it wrote: save, type, close before it lands", async () => {
    const { unmount } = open();
    const first = slowWrite();
    type("one\nB\n");
    await pass(600);
    type("one\nB\nC\n");
    unmount();
    await pass();
    // The closing save waits its turn instead of also expecting the old text.
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);

    first.land();
    await pass();
    expect(writes()).toEqual([
      ["one\nB\n", text("one\n")],
      ["one\nB\nC\n", text("one\nB\n")],
    ]);
    expect(disk).toBe("one\nB\nC\n");
    expect(useAppStore.getState().lastError).toBeNull();
  });

  it("raises no conflict when Save is pressed twice over one slow write", async () => {
    open();
    const first = slowWrite();
    type("one\ntwo\n");
    const save = () => fireEvent.keyDown(box(), { key: "s", metaKey: true });
    save();
    save();
    await pass();
    first.land();
    await pass();
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);
    expect(screen.queryByRole("alert")).toBeNull();
    expect(disk).toBe("one\ntwo\n");
  });
});

describe("FileEditor · closing while Keep mine is writing", () => {
  it("writes the buffer once, with no loss reported and no late write", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    type("one\nmine\nand more\n");
    const keep = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    unmount();
    await pass();
    // Counted the whole time, so the Git panel keeps waiting.
    expect(pending()).toBeGreaterThan(0);
    expect(useAppStore.getState().lastError).toBeNull();

    keep.land();
    await pass();
    expect(disk).toBe("one\nmine\nand more\n");
    expect(pending()).toBeUndefined();
    expect(useAppStore.getState().lastError).toBeNull();

    // Nothing left behind to fire later.
    const settled = writeCheckoutFile.mock.calls.length;
    await pass(5000);
    expect(writeCheckoutFile).toHaveBeenCalledTimes(settled);
  });

  it("says the edits were not saved when Keep mine then fails", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    const keep = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    unmount();
    keep.fail();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toContain("a.ts were not saved");
    expect(pending()).toBeUndefined();
  });
});

describe("FileEditor · edits it could not save are kept for the next opening", () => {
  const draft = () =>
    useAppStore.getState().editorDrafts[editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "a.ts")];
  /** Close on a conflict that is already showing. */
  async function closeOnConflict() {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    unmount();
    await pass();
  }

  it("keeps them when closed on a standing conflict, and writes nothing", async () => {
    await closeOnConflict();
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);
    expect(disk).toBe("theirs\n");
    expect(draft()).toBe("one\nmine\n");
    expect(useAppStore.getState().lastError).toContain("a.ts were not saved");
    expect(useAppStore.getState().lastError).toContain("They are kept until you quit");
  });

  it("keeps them when the change is only found by the closing save", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    unmount();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(draft()).toBe("one\nmine\n");
    expect(useAppStore.getState().lastError).toContain("They are kept");
  });

  it("shows them, with the choice, to the editor that opens the file next", async () => {
    await closeOnConflict();
    open();
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert").textContent).toContain("changed on disk");
    // Still not saved until a side is picked.
    type("one\nmine again\n");
    await pass(600);
    expect(disk).toBe("theirs\n");

    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\nmine again\n");
    expect(draft()).toBeUndefined();
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("drops them on Reload, and the file opens as it is on disk", async () => {
    await closeOnConflict();
    const second = open();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    expect(draft()).toBeUndefined();
    second.unmount();
    await pass();
    expect(draft()).toBeUndefined();

    open();
    expect(box().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("keeps them through any number of closings, saying so once", async () => {
    await closeOnConflict();
    useAppStore.setState({ lastError: null });
    const again = open();
    again.unmount();
    await pass();
    expect(draft()).toBe("one\nmine\n");
    expect(useAppStore.getState().lastError).toBeNull();
  });

  it("keeps the buffer as it is at each closing, not as it first was", async () => {
    await closeOnConflict();
    const again = open();
    type("one\nmine, reworked\n");
    again.unmount();
    await pass();
    expect(draft()).toBe("one\nmine, reworked\n");

    open();
    expect(box().value).toBe("one\nmine, reworked\n");
  });

  it("keeps nothing once the buffer is changed back to what the file holds", async () => {
    await closeOnConflict();
    const again = open();
    type("theirs\n");
    again.unmount();
    await pass();
    expect(draft()).toBeUndefined();

    // The older kept text does not come back.
    open();
    expect(box().value).toBe("theirs\n");
    expect(screen.queryByRole("alert")).toBeNull();
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);
  });

  it("has nothing to settle when the file now holds the same text", async () => {
    await closeOnConflict();
    disk = "one\nmine\n";
    open();
    await pass();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(draft()).toBeUndefined();
  });

  it("belongs to its own file, workspace and host", async () => {
    await closeOnConflict();
    const drafts = Object.keys(useAppStore.getState().editorDrafts);
    expect(drafts).toEqual([editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "a.ts")]);
    expect(drafts).not.toContain(editorDraftKey("studio", "a1", "a.ts"));
    expect(drafts).not.toContain(editorDraftKey(LOCAL_ENVIRONMENT_ID, "a2", "a.ts"));
  });
});

describe("FileEditor · its writes are counted until they settle", () => {
  it("counts the save it starts on closing, until that lands", async () => {
    const { unmount } = open();
    const write = slowWrite();
    type("one\ntwo\n");
    expect(pending()).toBeUndefined();
    unmount();
    expect(pending()).toBe(1);
    write.land();
    await pass();
    expect(pending()).toBeUndefined();
    expect(disk).toBe("one\ntwo\n");
  });

  it("stops counting a closing save that failed, and says it failed", async () => {
    const { unmount } = open();
    const write = slowWrite();
    type("one\ntwo\n");
    unmount();
    expect(pending()).toBe(1);
    write.fail();
    await pass();
    expect(pending()).toBeUndefined();
    expect(useAppStore.getState().lastError).toContain("Couldn't save a.ts");
  });

  it("counts an autosave while it is in flight", async () => {
    open();
    const write = slowWrite();
    type("one\ntwo\n");
    await pass(600);
    expect(pending()).toBe(1);
    write.land();
    await pass();
    expect(pending()).toBeUndefined();
  });

  it("starts no write, and counts none, when closed with nothing unsaved", () => {
    const { unmount } = open();
    unmount();
    expect(writeCheckoutFile).not.toHaveBeenCalled();
    expect(pending()).toBeUndefined();
  });
});

describe("FileEditor · Revert and the closing save", () => {
  it("leaves the reverted text on disk when the editor closes before Revert lands", async () => {
    const { unmount } = open();
    type("one\nB\n");
    await pass(600);
    const revert = slowWrite();
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    unmount();
    revert.land();
    await pass();
    expect(writes().map((w) => w[0])).toEqual(["one\nB\n", "one\n"]);
    expect(disk).toBe("one\n");
    expect(useAppStore.getState().lastError).toBeNull();
  });
  it("takes no typing while Revert is writing, so nothing typed can be lost to it", async () => {
    const { unmount } = open();
    type("one\nB\n");
    await pass(600);
    const revert = slowWrite();
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    expect(box().readOnly).toBe(true);
    type("one\nB\nC\n");
    expect(box().value).toBe("one\nB\n");

    unmount();
    revert.land();
    await pass();
    expect(writes().map((w) => w[0])).toEqual(["one\nB\n", "one\n"]);
    expect(disk).toBe("one\n");
  });

  it("takes typing again once Revert has landed, or has failed", async () => {
    open();
    type("one\nB\n");
    await pass(600);
    const revert = slowWrite();
    fireEvent.click(revertButton() as HTMLElement);
    await pass();
    revert.fail();
    await pass();
    expect(box().readOnly).toBe(false);
    type("one\nB\nC\n");
    await pass(600);
    expect(disk).toBe("one\nB\nC\n");
  });
});

describe("FileEditor · the Diff view follows the editor's writes", () => {
  const rev = () => screen.getByTestId("diff").getAttribute("data-rev");

  it("is asked for a new revision once Keep mine has written", async () => {
    open();
    type("one\nmine\n");
    fireEvent.click(screen.getByTitle("Show what the agent changed"));
    disk = "theirs\n";
    await pass(600);
    const before = rev();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\nmine\n");
    expect(rev()).not.toBe(before);
  });

  it("is asked for a new revision when an autosave lands while it shows", async () => {
    open();
    type("one\ntwo\n");
    fireEvent.click(screen.getByTitle("Show what the agent changed"));
    const before = rev();
    await pass(600);
    expect(rev()).not.toBe(before);
  });
});

describe("FileViewer · reading a file the editor is still saving", () => {
  const view = (diffBase: "head" | "fork") => (
    <FileViewer agent={agent} path="a.ts" diffBase={diffBase} onBack={() => {}} />
  );

  it("shows the closing save in the editor that replaces it, and the next save succeeds", async () => {
    const { rerender } = render(view("head"));
    await pass();
    type("one\nB\n");
    // Changing what diffs measure against remounts the editor: the old one
    // starts its closing save as the new load is asked for.
    const closing = slowWrite();
    rerender(view("fork"));
    await pass();
    expect(readCheckoutFile).toHaveBeenCalledTimes(1);

    closing.land();
    await pass();
    expect(readCheckoutFile).toHaveBeenCalledTimes(2);
    expect(box().value).toBe("one\nB\n");

    type("one\nB\nC\n");
    await pass(600);
    expect(disk).toBe("one\nB\nC\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("loads afresh on switching the base there and back while the save is still on its way", async () => {
    const { rerender } = render(view("head"));
    await pass();
    type("one\nB\n");
    const closing = slowWrite();
    rerender(view("fork"));
    rerender(view("head"));
    await pass();
    // Not the contents kept from the first visit to this base.
    expect(document.querySelector("textarea")).toBeNull();

    closing.land();
    await pass();
    expect(box().value).toBe("one\nB\n");
    type("one\nB\nC\n");
    await pass(600);
    expect(disk).toBe("one\nB\nC\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("reads at once when no save is on its way", async () => {
    render(view("head"));
    await pass();
    expect(readCheckoutFile).toHaveBeenCalledTimes(1);
    expect(box().value).toBe("one\n");
  });
});

describe("FileViewer · kept edits stay reachable", () => {
  const view = () =>
    render(<FileViewer agent={agent} path="a.ts" diffBase="head" onBack={() => {}} />);
  const key = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "a.ts");

  it("opens the editor on them though the file has become one it would not open", async () => {
    useAppStore.getState().keepEditorDraft(key, "one\nmine\n");
    readCheckoutFile.mockImplementation(async () => contents("", { binary: true }));
    view();
    await pass();
    expect(box().value).toBe("one\nmine\n");
    expect(screen.getByRole("alert")).toBeTruthy();

    // Settling it for the edits leaves the editor where it is.
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\nmine\n");
    expect(box().value).toBe("one\nmine\n");
    expect(screen.queryByRole("alert")).toBeNull();
  });

  it("shows the file as it is once they are given up", async () => {
    useAppStore.getState().keepEditorDraft(key, "one\nmine\n");
    readCheckoutFile.mockImplementation(async () => contents("", { binary: true }));
    view();
    await pass();
    fireEvent.click(screen.getByRole("button", { name: "Reload" }));
    await pass();
    expect(document.querySelector("textarea")).toBeNull();
    expect(screen.getByText("This is a binary file.")).toBeTruthy();
    expect(useAppStore.getState().editorDrafts[key]).toBeUndefined();
  });

  it("shows a file with no kept edits the usual way", async () => {
    readCheckoutFile.mockImplementation(async () => contents("", { binary: true }));
    view();
    await pass();
    expect(screen.getByText("This is a binary file.")).toBeTruthy();
  });
});

describe("FileEditor · kept edits over a file that is not on disk", () => {
  const key = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "a.ts");
  const draft = () => useAppStore.getState().editorDrafts[key];
  /** The file as shown once deleted: the text it held, and no file on disk. */
  const deleted = () => contents("one\n", { status: "D", missing: true });

  it("keeps the choice though the kept text is the text the deleted file is shown as", async () => {
    disk = null;
    useAppStore.getState().keepEditorDraft(key, "one\n");
    open(deleted());
    await pass();
    expect(screen.getByRole("alert")).toBeTruthy();
    expect(draft()).toBe("one\n");

    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    await pass();
    expect(disk).toBe("one\n");
    expect(draft()).toBeUndefined();
  });

  it("keeps a buffer restored to that text when the conflicted editor closes", async () => {
    // Shown as deleted; typing finds the file has come back as something else.
    disk = null;
    const { unmount } = open(deleted());
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    expect(screen.getByRole("alert")).toBeTruthy();

    // Back to the text it was shown as, which disk does not hold.
    type("one\n");
    unmount();
    await pass();
    expect(draft()).toBe("one\n");
    expect(disk).toBe("theirs\n");
  });

  it("still settles kept text that an existing file already holds", async () => {
    disk = "one\n";
    useAppStore.getState().keepEditorDraft(key, "one\n");
    open();
    await pass();
    expect(screen.queryByRole("alert")).toBeNull();
    expect(draft()).toBeUndefined();
  });

  it("writes nothing and keeps nothing when an untouched deleted file is closed", async () => {
    disk = null;
    const { unmount } = open(deleted());
    unmount();
    await pass();
    expect(writeCheckoutFile).not.toHaveBeenCalled();
    expect(disk).toBeNull();
    expect(draft()).toBeUndefined();
  });
});
