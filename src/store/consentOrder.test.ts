// The two consent switches and the disclosure reach the backend strictly in
// the order the user made them. The disclosure releases what was held for it,
// so one that overtook an opt-out would send what the user had just declined.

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
    dataSharingDisclosed: vi.fn(() => Promise.resolve()),
  };
  const store = create<AppState>()(
    (set, get) => ({ ...createAccountSlice(set, get, { api } as unknown as Engine) }) as AppState,
  );
  return { api, store };
}

describe("consent writes", () => {
  it("hold the disclosure back until an opt-out before it has been written", async () => {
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
    expect(api.dataSharingDisclosed).toHaveBeenCalledTimes(1);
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

  it("carry on after a write the backend refused", async () => {
    const { api, store } = makeStore();
    const refused = deferred();
    api.setTelemetryEnabled.mockReturnValue(refused.promise);

    store.getState().setTelemetryEnabled(false);
    store.getState().dataSharingDisclosed();
    refused.reject(new Error("no"));
    await settle();
    expect(api.dataSharingDisclosed).toHaveBeenCalledTimes(1);
  });
});
