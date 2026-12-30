import { describe, expect, it, vi } from "vitest";
import {
  discardEditors,
  editorsReleased,
  type FlushOutcome,
  type OpenEditor,
  trackEditor,
  UnsavedEditsError,
  withEditorsSettled,
} from "./openEditors";

/** A promise and the way to settle it from outside. */
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
const tick = () => new Promise((r) => setTimeout(r, 0));
const OK: FlushOutcome = { ok: true };
const editor = (over: Partial<OpenEditor> = {}): OpenEditor => ({
  flush: vi.fn(async () => OK),
  reconcile: vi.fn(),
  discard: vi.fn(),
  ...over,
});

describe("withEditorsSettled", () => {
  it("runs the operation only once every unsaved edit is on disk", async () => {
    const saved = deferred();
    const order: string[] = [];
    const off = trackEditor(
      "a1",
      editor({
        flush: async () => {
          await saved.promise;
          order.push("flushed");
          return OK;
        },
      }),
    );
    const done = withEditorsSettled("a1", async () => void order.push("ran"));
    await tick();
    expect(order).toEqual([]);
    saved.resolve();
    await done;
    expect(order).toEqual(["flushed", "ran"]);
    off();
  });

  it.each([
    ["failed", "could not be saved"],
    ["conflict", "conflict with a change on disk"],
  ] as const)("does not run when an edit ended %s, and says which file", async (why, words) => {
    const ran = vi.fn(async () => {});
    const stuck = editor({ flush: async () => ({ ok: false, path: "src/a.ts", why }) });
    const off = trackEditor("a1", stuck);
    const attempt = withEditorsSettled("a1", ran);
    await expect(attempt).rejects.toBeInstanceOf(UnsavedEditsError);
    await attempt.catch((e) => {
      expect(String(e)).toContain("src/a.ts");
      expect(String(e)).toContain(words);
      expect(String(e)).not.toMatch(/^\w*Error:/);
    });
    expect(ran).not.toHaveBeenCalled();
    // Nothing ran, so nothing is held and nobody is asked to look again.
    await editorsReleased("a1");
    expect(stuck.reconcile).not.toHaveBeenCalled();
    off();
  });

  it("holds editors' writes while it runs, and has them look again after", async () => {
    const op = deferred();
    const e = editor();
    const off = trackEditor("a1", e);
    const done = withEditorsSettled("a1", () => op.promise);
    await tick();

    let released = false;
    void editorsReleased("a1").then(() => {
      released = true;
    });
    await tick();
    expect(released).toBe(false);
    expect(e.reconcile).not.toHaveBeenCalled();

    op.resolve();
    await done;
    await tick();
    expect(released).toBe(true);
    expect(e.reconcile).toHaveBeenCalledTimes(1);
    off();
  });

  it("releases and reconciles when the operation fails", async () => {
    const e = editor();
    const off = trackEditor("a1", e);
    await expect(withEditorsSettled("a1", () => Promise.reject(new Error("no")))).rejects.toThrow(
      "no",
    );
    await editorsReleased("a1");
    expect(e.reconcile).toHaveBeenCalledTimes(1);
    off();
  });

  it("stays held until the last of two overlapping operations ends", async () => {
    const first = deferred();
    const second = deferred();
    const a = withEditorsSettled("a1", () => first.promise);
    const b = withEditorsSettled("a1", () => second.promise);
    await tick();
    let released = false;
    void editorsReleased("a1").then(() => {
      released = true;
    });
    first.resolve();
    await a;
    await tick();
    expect(released).toBe(false);
    second.resolve();
    await b;
    await tick();
    expect(released).toBe(true);
  });

  it("touches no other agent's editors, and is free with none open", async () => {
    const other = editor();
    const off = trackEditor("a2", other);
    expect(await withEditorsSettled("a1", async () => "ok")).toBe("ok");
    await editorsReleased("a1");
    expect(other.flush).not.toHaveBeenCalled();
    expect(other.reconcile).not.toHaveBeenCalled();
    off();
  });

  it("forgets an editor once it unregisters", async () => {
    const e = editor();
    trackEditor("a1", e)();
    await withEditorsSettled("a1", async () => {});
    expect(e.flush).not.toHaveBeenCalled();
  });
});

describe("discardEditors", () => {
  it("has every editor of the agent drop what it holds, and no other's", () => {
    const mine = editor();
    const theirs = editor();
    const offA = trackEditor("a1", mine);
    const offB = trackEditor("a2", theirs);
    discardEditors("a1");
    expect(mine.discard).toHaveBeenCalledTimes(1);
    expect(theirs.discard).not.toHaveBeenCalled();
    offA();
    offB();
  });
});
