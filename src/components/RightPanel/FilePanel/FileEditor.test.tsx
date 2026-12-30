// @vitest-environment happy-dom
// The file under the editor is not the editor's alone: the agent and git
// write it too. What these pin down: a save names the text it expects to
// replace and never overwrites anything else; a change found that way stops
// saving until the user picks a side; and every write is counted in the
// store until it settles, so the Git panel can wait for it.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { writeCheckoutFile } = vi.hoisted(() => ({ writeCheckoutFile: vi.fn() }));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api: { writeCheckoutFile } };
});
// Highlighting and the diff view have nothing to say about saving.
vi.mock("@/components/RightPanel/Code/DiffView", () => ({ FileDiff: () => null }));
vi.mock("@/util/highlight", () => ({ highlightToHtml: (s: string) => s }));

import type { AgentRecord, CheckoutFileContents, WriteOutcome } from "@/api";
import { useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { gitScopeKey } from "@/store/git";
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

/** The file as the checkout holds it. The write mock is the host's guarded
 *  write over it: with `expected`, nothing is written unless it matches. */
let disk = "";
const guardedWrite = (_a: string, _p: string, text: string, expected?: string): WriteOutcome => {
  if (expected !== undefined && expected !== disk) return "changed";
  disk = text;
  return "written";
};
/** Hold the next write open: it lands (or fails) when told to. */
function slowWrite() {
  let land = () => {};
  let fail = () => {};
  writeCheckoutFile.mockImplementationOnce(
    (...args: Parameters<typeof guardedWrite>) =>
      new Promise<WriteOutcome>((resolve, reject) => {
        land = () => resolve(guardedWrite(...args));
        fail = () => reject(new Error("disk full"));
      }),
  );
  return { land: () => land(), fail: () => fail() };
}

const onReload = vi.fn();
const open = (file = contents(disk)) =>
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
const pending = () => useAppStore.getState().editorSaves[gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1")];
const revertButton = () => screen.queryByTitle("Discard edits, restore the agent's version");

beforeEach(() => {
  vi.useFakeTimers();
  useAppStore.setState(useAppStore.getInitialState(), true);
  disk = "one\n";
  onReload.mockReset();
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
      ["one\ntwo\n", "one\n"],
      ["one\ntwo\nthree\n", "one\ntwo\n"],
    ]);
    expect(disk).toBe("one\ntwo\nthree\n");
  });

  it("expects nothing on disk for a file shown from its deleted contents", async () => {
    disk = "";
    open(contents("one\n", { status: "D" }));
    type("one\nagain\n");
    await pass(600);
    expect(writes()).toEqual([["one\nagain\n", ""]]);
    expect(disk).toBe("one\nagain\n");
  });

  it("guards the save it makes on closing", async () => {
    const { unmount } = open();
    type("one\ntwo\n");
    unmount();
    await pass();
    expect(writes()).toEqual([["one\ntwo\n", "one\n"]]);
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
    expect(writes().at(-1)).toEqual(["one\nmine too\nand on\n", "one\nmine too\n"]);
  });

  it("keeps what is typed while Keep mine is writing, and saves it after", async () => {
    await conflict();
    const write = slowWrite();
    fireEvent.click(screen.getByRole("button", { name: "Keep mine" }));
    type("one\nmine\nand more\n");
    write.land();
    await pass();
    expect(box().value).toBe("one\nmine\nand more\n");
    expect(disk).toBe("one\nmine\n");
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

describe("FileEditor · closing on edits it could not save", () => {
  it("writes nothing over a change found by the closing save, and says so", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    unmount();
    await pass();
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toContain("a.ts were not saved");
  });

  it("says so when closed with a conflict still standing", async () => {
    const { unmount } = open();
    disk = "theirs\n";
    type("one\nmine\n");
    await pass(600);
    unmount();
    await pass();
    expect(writeCheckoutFile).toHaveBeenCalledTimes(1);
    expect(disk).toBe("theirs\n");
    expect(useAppStore.getState().lastError).toContain("a.ts were not saved");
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
