import { describe, expect, it, vi } from "vitest";
import { editorsReleased, trackEditor, withEditorsSettled } from "./openEditors";

/** A promise and the way to settle it from outside. */
function deferred() {
  let resolve!: () => void;
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}
const tick = () => new Promise((r) => setTimeout(r, 0));

describe("withEditorsSettled", () => {
  it("runs the operation only once every unsaved edit is on disk", async () => {
    const saved = deferred();
    const order: string[] = [];
    const off = trackEditor("a1", {
      flush: () => saved.promise.then(() => void order.push("flushed")),
      reconcile: () => {},
    });
    const done = withEditorsSettled("a1", async () => void order.push("ran"));
    await tick();
    expect(order).toEqual([]);
    saved.resolve();
    await done;
    expect(order).toEqual(["flushed", "ran"]);
    off();
  });

  it("holds editors' writes while it runs, and has them look again after", async () => {
    const op = deferred();
    const reconcile = vi.fn();
    const off = trackEditor("a1", { flush: async () => {}, reconcile });
    const done = withEditorsSettled("a1", () => op.promise);
    await tick();

    let released = false;
    void editorsReleased("a1").then(() => {
      released = true;
    });
    await tick();
    expect(released).toBe(false);
    expect(reconcile).not.toHaveBeenCalled();

    op.resolve();
    await done;
    await tick();
    expect(released).toBe(true);
    expect(reconcile).toHaveBeenCalledTimes(1);
    off();
  });

  it("releases and reconciles when the operation fails", async () => {
    const reconcile = vi.fn();
    const off = trackEditor("a1", { flush: async () => {}, reconcile });
    await expect(withEditorsSettled("a1", () => Promise.reject(new Error("no")))).rejects.toThrow(
      "no",
    );
    await editorsReleased("a1");
    expect(reconcile).toHaveBeenCalledTimes(1);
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
    const other = { flush: vi.fn(async () => {}), reconcile: vi.fn() };
    const off = trackEditor("a2", other);
    expect(await withEditorsSettled("a1", async () => "ok")).toBe("ok");
    await editorsReleased("a1");
    expect(other.flush).not.toHaveBeenCalled();
    expect(other.reconcile).not.toHaveBeenCalled();
    off();
  });

  it("forgets an editor once it unregisters", async () => {
    const editor = { flush: vi.fn(async () => {}), reconcile: vi.fn() };
    trackEditor("a1", editor)();
    await withEditorsSettled("a1", async () => {});
    expect(editor.flush).not.toHaveBeenCalled();
  });
});
