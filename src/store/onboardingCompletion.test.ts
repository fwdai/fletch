// Onboarding is stored as complete only after the backend has stored the
// data-sharing disclosure and the choices made on it. A stored completion is
// what tells the next launch the disclosure was passed, so one written beside
// a disclosure that then failed — or that the app quit before sending — would
// have the next launch reporting on defaults nobody agreed to.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";

const { setSetting } = vi.hoisted(() => ({
  setSetting: vi.fn<(key: string, value: unknown) => Promise<void>>(() => Promise.resolve()),
}));
vi.mock("@/storage/settings", () => ({ setSetting }));
vi.mock("@/storage/projectFocus", () => ({
  loadProjectFocus: vi.fn(),
  saveProjectFocus: vi.fn(),
}));

import type { Engine } from "@/api/engine";
import { createAccountSlice } from "./account";
import type { AppState } from "./types";
import { createUiSlice } from "./ui";

type Choices = { usage: boolean; crashes: boolean };

/** Let every already-settled promise run its continuations. */
const settle = () => new Promise((r) => setTimeout(r, 0));

function makeStore() {
  const api = {
    setTelemetryEnabled: vi.fn(() => Promise.resolve()),
    setCrashReportsEnabled: vi.fn(() => Promise.resolve()),
    dataSharingDisclosed: vi.fn<(choices: Choices) => Promise<void>>(() => Promise.resolve()),
    boxImageInstall: vi.fn(() => Promise.resolve()),
  };
  const engine = { api, hostId: "local" } as unknown as Engine;
  const store = create<AppState>()(
    (set, get) =>
      ({
        ...createAccountSlice(set, get, engine),
        ...createUiSlice(set, get, engine),
      }) as AppState,
  );
  store.setState({ lastError: null, onboardingOpen: true, onboardingComplete: false });
  return { api, store };
}

const storedComplete = () =>
  setSetting.mock.calls.some(([key, value]) => key === "onboardingComplete" && value === "true");

describe("closing a first-run onboarding", () => {
  beforeEach(() => setSetting.mockClear());

  it("stores completion only once the disclosure has been stored", async () => {
    const { api, store } = makeStore();
    let stored!: () => void;
    api.dataSharingDisclosed.mockReturnValue(new Promise<void>((resolve) => (stored = resolve)));

    store.getState().setTelemetryEnabled(false);
    store.getState().closeOnboarding();
    await settle();

    // The overlay is gone, but nothing the next launch would trust is written.
    expect(store.getState().onboardingOpen).toBe(false);
    expect(api.dataSharingDisclosed).toHaveBeenCalledWith({ usage: false, crashes: true });
    expect(storedComplete()).toBe(false);

    stored();
    await settle();
    expect(storedComplete()).toBe(true);
  });

  // The restart this leaves behind: no stored completion and no stored
  // disclosure, so the backend holds everything and the welcome comes back
  // (`DataSharing::read` in Rust has the other half of this).
  it("never stores completion when the disclosure was refused", async () => {
    const { api, store } = makeStore();
    api.dataSharingDisclosed.mockRejectedValue(new Error("disk full"));

    store.getState().closeOnboarding();
    await settle();

    expect(storedComplete()).toBe(false);
    expect(store.getState().lastError).toContain("disk full");
    expect(store.getState().onboardingOpen).toBe(false);
  });

  it("stores a replay's completion without a disclosure", async () => {
    const { api, store } = makeStore();
    store.setState({ onboardingComplete: true });

    store.getState().closeOnboarding();
    await settle();

    expect(api.dataSharingDisclosed).not.toHaveBeenCalled();
    expect(storedComplete()).toBe(true);
  });
});
