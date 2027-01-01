// @vitest-environment happy-dom
// Every write the editor makes is counted in the store until it settles, so
// the Git panel can wait for it: closing the editor only starts its last
// save, and an action taken before that lands would miss the edit.

import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

const { writeCheckoutFile } = vi.hoisted(() => ({ writeCheckoutFile: vi.fn() }));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api: { writeCheckoutFile } };
});
// Highlighting and the diff view have nothing to say about saving.
vi.mock("@/components/RightPanel/Code/DiffView", () => ({ FileDiff: () => null }));
vi.mock("@/util/highlight", () => ({ highlightToHtml: (s: string) => s }));

import type { AgentRecord, CheckoutFileContents } from "@/api";
import { useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { gitScopeKey } from "@/store/git";
import { act, fireEvent, render } from "@/test/render";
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
const file: CheckoutFileContents = {
  text: "one\n",
  lang: "ts",
  status: "M",
  chg_add: [],
  chg_mod: [],
  binary: false,
  too_large: false,
};

/** Settle the write in flight: `land()` or `fail()`. */
let land = () => {};
let fail = () => {};
const pending = () =>
  useAppStore.getState().checkoutWrites[gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1")];
const open = () =>
  render(
    <FileEditor
      agent={agent}
      path="a.ts"
      name="a.ts"
      dir=""
      file={file}
      diffBase="head"
      onBack={() => {}}
    />,
  );
const type = (text: string) =>
  fireEvent.change(document.querySelector("textarea") as HTMLTextAreaElement, {
    target: { value: text },
  });
const pass = (ms = 0) => act(() => vi.advanceTimersByTimeAsync(ms));

beforeEach(() => {
  vi.useFakeTimers();
  useAppStore.setState(useAppStore.getInitialState(), true);
  writeCheckoutFile.mockReset().mockImplementation(
    () =>
      new Promise<void>((resolve, reject) => {
        land = resolve;
        fail = () => reject(new Error("disk full"));
      }),
  );
});
afterEach(() => vi.useRealTimers());

describe("FileEditor · its writes are counted until they settle", () => {
  it("counts the save it starts on closing, until that lands", async () => {
    const { unmount } = open();
    type("one\ntwo\n");
    expect(pending()).toBeUndefined();
    unmount();
    expect(writeCheckoutFile).toHaveBeenCalledWith("a1", "a.ts", "one\ntwo\n");
    expect(pending()).toBe(1);
    land();
    await pass();
    expect(pending()).toBeUndefined();
  });

  it("stops counting a closing save that failed, and says it failed", async () => {
    const { unmount } = open();
    type("one\ntwo\n");
    unmount();
    expect(pending()).toBe(1);
    fail();
    await pass();
    expect(pending()).toBeUndefined();
    expect(useAppStore.getState().lastError).toContain("Couldn't save a.ts");
  });

  it("counts an autosave while it is in flight", async () => {
    open();
    type("one\ntwo\n");
    await pass(600);
    expect(pending()).toBe(1);
    land();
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
