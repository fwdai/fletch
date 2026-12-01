// The two consent switches and the disclosure reach the backend strictly in
// the order the user made them, and the disclosure carries the two choices
// itself: it releases what was held for it, so it must never act on a choice
// the user had just withdrawn — whether the switch's own write was slow or
// failed outright.

import { describe, expect, it, vi } from "vitest";
import { create } from "zustand";
import type { Engine } from "@/api/engine";
import { createAccountSlice } from "./account";
import type { AppState } from "./types";

/** A promise the test settles by hand, to hold a write in flight. */
function deferred() {
  let resolve!: () => void;
  let reject!: (e: unknown) => void;
  const promise = new Promise<void>((res, rej) => {
    resolve = res;
    reject = rej;
  });
  return { promise, resolve, reject };
}

/** Let every already-settled promise run its continuations. */
const settle = () => new Promise((r) => setTimeout(r, 0));

function makeStore() {
  const api = {
    setTelemetryEnabled: vi.fn<(enabled: boolean) => Promise<void>>(),
    setCrashReportsEnabled: vi.fn<(enabled: boolean) => Promise<void>>(),
    dataSharingDisclosed: vi.fn<(choices: { usage: boolean; crashes: boolean }) => Promise<void>>(
      () => Promise.resolve(),
    ),
  };
  const store = create<AppState>()(
    (set, get) => ({ ...createAccountSlice(set, get, { api } as unknown as Engine) }) as AppState,
  );
  // The slice's defaults — both reports on — plus the one field of another
  // slice it writes to.
  store.setState({ lastError: null });
  return { api, store };
}

describe("consent writes", () => {
  it("hold the disclosure back until the switches before it have been written", async () => {
    const { api, store } = makeStore();
    const usage = deferred();
    const crashes = deferred();
    api.setTelemetryEnabled.mockReturnValue(usage.promise);
    api.setCrashReportsEnabled.mockReturnValue(crashes.promise);

    // Untick both boxes, then "Get started", faster than the backend answers.
    store.getState().setTelemetryEnabled(false);
    store.getState().setCrashReportsEnabled(false);
    store.getState().dataSharingDisclosed();
    await settle();

    expect(api.setTelemetryEnabled).toHaveBeenCalledWith(false);
    expect(api.setCrashReportsEnabled).not.toHaveBeenCalled();
    expect(api.dataSharingDisclosed).not.toHaveBeenCalled();

    usage.resolve();
    await settle();
    expect(api.setCrashReportsEnabled).toHaveBeenCalledWith(false);
    expect(api.dataSharingDisclosed).not.toHaveBeenCalled();

    crashes.resolve();
    await settle();
    expect(api.dataSharingDisclosed.mock.calls).toEqual([[{ usage: false, crashes: false }]]);
  });

  it("send a switch flipped twice in the order it was flipped", async () => {
    const { api, store } = makeStore();
    const first = deferred();
    api.setTelemetryEnabled.mockReturnValueOnce(first.promise).mockResolvedValue();

    store.getState().setTelemetryEnabled(false);
    store.getState().setTelemetryEnabled(true);
    await settle();
    expect(api.setTelemetryEnabled.mock.calls).toEqual([[false]]);

    first.resolve();
    await settle();
    expect(api.setTelemetryEnabled.mock.calls).toEqual([[false], [true]]);
  });

  // The opt-out's own write never reached the backend, which therefore still
  // holds its default: on. The disclosure must not release on the strength of
  // that — it hands over the choice itself, for the backend to apply first.
  it("carry a refused opt-out in the disclosure, and report the refusal", async () => {
    const { api, store } = makeStore();
    api.setTelemetryEnabled.mockRejectedValue(new Error("database is locked"));

    store.getState().setTelemetryEnabled(false);
    store.getState().dataSharingDisclosed();
    await settle();

    expect(api.dataSharingDisclosed.mock.calls).toEqual([[{ usage: false, crashes: true }]]);
    expect(store.getState().lastError).toContain("database is locked");
    // The disclosure stored the opt-out the switch could not, so off it is.
    expect(store.getState().telemetryEnabled).toBe(false);
  });

  it("report a disclosure the backend refused", async () => {
    const { api, store } = makeStore();
    api.dataSharingDisclosed.mockRejectedValue(new Error("disk full"));

    store.getState().dataSharingDisclosed();
    await settle();
    expect(store.getState().lastError).toContain("disk full");
  });
});

/** A backend that holds the two switches, and can be told to refuse writes:
 *  what is actually in effect, to hold the store against. */
function makeBackend() {
  const held = { telemetryEnabled: true, crashReportsEnabled: true };
  let refusing = false;
  const write = (apply: () => void) => () =>
    refusing ? Promise.reject(new Error("database is locked")) : Promise.resolve(apply());
  const { api, store } = makeStore();
  api.setTelemetryEnabled.mockImplementation((enabled) =>
    write(() => {
      held.telemetryEnabled = enabled;
    })(),
  );
  api.setCrashReportsEnabled.mockImplementation((enabled) =>
    write(() => {
      held.crashReportsEnabled = enabled;
    })(),
  );
  const shown = () => {
    const { telemetryEnabled, crashReportsEnabled } = store.getState();
    return { telemetryEnabled, crashReportsEnabled };
  };
  const refuse = (on: boolean) => {
    refusing = on;
  };
  return { held, store, shown, refuse };
}

// A switch must never sit at "off" while the backend goes on reporting. When
// the backend refuses a write, reporting stands where it stood, so the switch
// goes back there and says why.
describe("a consent write the backend refused", () => {
  it("puts the usage switch back where reporting actually stands", async () => {
    const { held, store, shown, refuse } = makeBackend();
    refuse(true);

    store.getState().setTelemetryEnabled(false);
    expect(store.getState().telemetryEnabled).toBe(false);
    await settle();

    expect(held.telemetryEnabled).toBe(true);
    expect(shown()).toEqual(held);
    expect(store.getState().lastError).toContain("database is locked");
  });

  it("puts the crash-report switch back where reporting actually stands", async () => {
    const { held, store, shown, refuse } = makeBackend();
    refuse(true);

    store.getState().setCrashReportsEnabled(false);
    await settle();

    expect(held.crashReportsEnabled).toBe(true);
    expect(shown()).toEqual(held);
    expect(store.getState().lastError).toContain("database is locked");
  });

  it("shows what the backend holds after any mix of accepted and refused writes", async () => {
    const { held, store, shown, refuse } = makeBackend();

    // Off is accepted; the change of mind after it is refused.
    store.getState().setTelemetryEnabled(false);
    await settle();
    refuse(true);
    store.getState().setTelemetryEnabled(true);
    await settle();
    expect(held.telemetryEnabled).toBe(false);
    expect(shown()).toEqual(held);

    // Flipped twice, both refused: back to where it started, not to the
    // value in between.
    store.getState().setCrashReportsEnabled(false);
    store.getState().setCrashReportsEnabled(true);
    store.getState().setCrashReportsEnabled(false);
    await settle();
    expect(held.crashReportsEnabled).toBe(true);
    expect(shown()).toEqual(held);

    // And once the backend answers again, a click sticks.
    refuse(false);
    store.getState().setCrashReportsEnabled(false);
    await settle();
    expect(held.crashReportsEnabled).toBe(false);
    expect(shown()).toEqual(held);
  });

  it("keeps showing the latest click while an earlier write is still out", async () => {
    const { api, store } = makeStore();
    const first = deferred();
    api.setTelemetryEnabled.mockReturnValueOnce(first.promise).mockResolvedValue();

    store.getState().setTelemetryEnabled(false);
    store.getState().setTelemetryEnabled(true);
    first.reject(new Error("no"));
    await settle();
    // The refused "off" does not drag the switch anywhere: the "on" after it
    // was accepted, and on is what shows.
    expect(store.getState().telemetryEnabled).toBe(true);
  });
});
