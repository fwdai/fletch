// The Git panel's busy lock and outcome notice: one action per checkout per
// host, held in the store so it outlives the panel section that started it
// (the section mounts per checkout), keyed by the host it began on, and
// released only by its holder.

import { beforeEach, describe, expect, it, vi } from "vitest";
import { create } from "zustand";

vi.mock("@/api", () => ({ api: {} }));
vi.mock("@/storage/settings", () => ({ setSetting: vi.fn() }));

import { activeEngine } from "@/api/engine";
import { dropAgentEntries } from "@/helpers/agentLookups";
import { editorDraftKey, withoutAgentDrafts } from "./editorDrafts";
import { LOCAL_ENVIRONMENT_ID, setEnvironmentsSource } from "./environments";
import { checkoutAtRest, checkoutKey, createGitSlice, gitScopeKey } from "./git";
import type { AppState } from "./types";

const makeStore = () =>
  create<AppState>()(
    (set, get) =>
      ({ ...createGitSlice(set, get, activeEngine), setLastError: vi.fn() }) as unknown as AppState,
  );

/** A promise the test resolves by hand. */
const deferred = <T>() => {
  let resolve!: (v: T) => void;
  const promise = new Promise<T>((r) => {
    resolve = r;
  });
  return { promise, resolve };
};

const local = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");
const host = gitScopeKey("host-1", "a1");

beforeEach(() =>
  setEnvironmentsSource(() => ({ activeEnvironmentId: LOCAL_ENVIRONMENT_ID, environments: {} })),
);

describe("runGitBusy", () => {
  it("holds the verb for the checkout while the action runs, then lets go", async () => {
    const store = makeStore();
    const push = deferred<string>();
    const run = store.getState().runGitBusy(local, "Pushing…", () => push.promise);
    expect(store.getState().gitBusy[local]).toBe("Pushing…");

    push.resolve("pushed");
    expect(await run).toBe("pushed");
    expect(store.getState().gitBusy).toEqual({});
  });

  it("is exclusive: a second action on a busy checkout does nothing", async () => {
    const store = makeStore();
    const first = deferred<void>();
    const second = vi.fn(async () => "ran");
    const held = store.getState().runGitBusy(local, "Pushing…", () => first.promise);

    expect(await store.getState().runGitBusy(local, "Merging…", second)).toBeUndefined();
    expect(second).not.toHaveBeenCalled();
    // Still the first action's lock, with the first action's verb.
    expect(store.getState().gitBusy[local]).toBe("Pushing…");

    first.resolve();
    await held;
    expect(store.getState().gitBusy).toEqual({});
    // Free again: the refused action can be asked for once more.
    expect(await store.getState().runGitBusy(local, "Merging…", second)).toBe("ran");
  });

  it("keeps the same checkout on two hosts apart, and releases only its own", async () => {
    const store = makeStore();
    const a = deferred<void>();
    const b = deferred<void>();
    // Hosts reuse agent ids: the push on this Mac is not host-1's.
    const onLocal = store.getState().runGitBusy(local, "Pushing…", () => a.promise);
    const onHost = store.getState().runGitBusy(host, "Rebasing…", () => b.promise);
    expect(store.getState().gitBusy).toEqual({ [local]: "Pushing…", [host]: "Rebasing…" });

    a.resolve();
    await onLocal;
    expect(store.getState().gitBusy).toEqual({ [host]: "Rebasing…" });
    b.resolve();
    await onHost;
    expect(store.getState().gitBusy).toEqual({});
  });

  it("releases on failure too", async () => {
    const store = makeStore();
    await expect(
      store.getState().runGitBusy(local, "Pushing…", async () => {
        throw new Error("boom");
      }),
    ).rejects.toThrow("boom");
    expect(store.getState().gitBusy).toEqual({});
  });
});

describe("noteGitAction", () => {
  it("posts the outcome under the key the action started with, not the host on screen", () => {
    const store = makeStore();
    // The panel on this Mac began the push and kept its scoped key; the user
    // has since switched to host-1. The confirmation is still this Mac's.
    setEnvironmentsSource(() => ({ activeEnvironmentId: "host-1", environments: {} }));
    store.getState().noteGitAction(local, "Pushed to origin");
    expect(store.getState().gitNotices).toEqual({ [local]: "Pushed to origin" });
  });
});

describe("trackCheckoutWrite", () => {
  const key = gitScopeKey(LOCAL_ENVIRONMENT_ID, "a1");
  const flushed = () => new Promise((r) => setTimeout(r, 0));

  it("counts a write until it lands", async () => {
    const store = makeStore();
    const save = deferred<void>();
    store.getState().trackCheckoutWrite(key, save.promise);
    expect(store.getState().checkoutWrites[key]).toBe(1);
    save.resolve();
    await flushed();
    expect(key in store.getState().checkoutWrites).toBe(false);
  });

  it("stops counting a write that failed: nothing is left to wait for", async () => {
    const store = makeStore();
    store.getState().trackCheckoutWrite(key, Promise.reject(new Error("disk full")));
    await flushed();
    expect(key in store.getState().checkoutWrites).toBe(false);
  });

  it("counts overlapping writes until the last settles, per agent and host", async () => {
    const store = makeStore();
    const first = deferred<void>();
    const second = deferred<void>();
    const elsewhere = gitScopeKey("studio", "a1");
    store.getState().trackCheckoutWrite(key, first.promise);
    store.getState().trackCheckoutWrite(key, second.promise);
    store.getState().trackCheckoutWrite(elsewhere, deferred<void>().promise);
    expect(store.getState().checkoutWrites[key]).toBe(2);
    first.resolve();
    await flushed();
    expect(store.getState().checkoutWrites[key]).toBe(1);
    second.resolve();
    await flushed();
    expect(key in store.getState().checkoutWrites).toBe(false);
    expect(store.getState().checkoutWrites[elsewhere]).toBe(1);
  });
});

describe("checkoutAtRest", () => {
  const atRest = (over: Partial<Pick<AppState, "checkoutWrites" | "gitBusy">>) =>
    checkoutAtRest({ checkoutWrites: {}, gitBusy: {}, ...over }, LOCAL_ENVIRONMENT_ID, "a1");
  const scoped = (checkout: string) => gitScopeKey(LOCAL_ENVIRONMENT_ID, checkout);

  it("is at rest with nothing on its way", () => {
    expect(atRest({})).toBe(true);
  });

  it("is not while one of the Code panel's writes is landing", () => {
    expect(atRest({ checkoutWrites: { [scoped("a1")]: 1 } })).toBe(false);
  });

  it("is not while a git action runs on any of the agent's checkouts", () => {
    expect(atRest({ gitBusy: { [scoped("a1")]: "Stashing…" } })).toBe(false);
    expect(atRest({ gitBusy: { [scoped(checkoutKey("a1", "api"))]: "Pulling…" } })).toBe(false);
  });

  it("does not wait on another agent, or on the same id on another host", () => {
    expect(atRest({ gitBusy: { [scoped("a10")]: "Stashing…" } })).toBe(true);
    expect(atRest({ checkoutWrites: { [scoped("a2")]: 1 } })).toBe(true);
    expect(atRest({ gitBusy: { [gitScopeKey("studio", "a1")]: "Stashing…" } })).toBe(true);
  });
});

describe("editor drafts", () => {
  const key = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "src/a.ts");

  it("keeps one per file until it is dropped", () => {
    const store = makeStore();
    store.getState().keepEditorDraft(key, "mine");
    store.getState().keepEditorDraft(key, "mine, later");
    expect(store.getState().editorDrafts).toEqual({ [key]: "mine, later" });
    store.getState().dropEditorDraft(key);
    expect(store.getState().editorDrafts).toEqual({});
  });

  it("leaves the store as it is when there is nothing to drop", () => {
    const store = makeStore();
    const before = store.getState().editorDrafts;
    store.getState().dropEditorDraft(key);
    expect(store.getState().editorDrafts).toBe(before);
  });

  it("tells files, agents and hosts apart", () => {
    const keys = [
      key,
      editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "src/b.ts"),
      editorDraftKey(LOCAL_ENVIRONMENT_ID, "a2", "src/a.ts"),
      editorDraftKey("studio", "a1", "src/a.ts"),
    ];
    expect(new Set(keys).size).toBe(4);
  });

  it("forgets an archived agent's drafts and no one else's", () => {
    const other = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a10", "src/a.ts");
    const elsewhere = editorDraftKey("studio", "a1", "src/a.ts");
    const drafts = {
      [key]: "x",
      [editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "b.ts")]: "y",
      [other]: "z",
      [elsewhere]: "w",
    };
    expect(withoutAgentDrafts(drafts, LOCAL_ENVIRONMENT_ID, "a1")).toEqual({
      [other]: "z",
      [elsewhere]: "w",
    });
    expect(withoutAgentDrafts(drafts, LOCAL_ENVIRONMENT_ID, "nobody")).toBe(drafts);
  });
});

describe("dropAgentEntries · editor drafts", () => {
  /** The per-agent maps the cleanup reads, empty but for the drafts. */
  const stateWith = (editorDrafts: Record<string, string>) =>
    ({
      managedLogs: {},
      transcriptLoading: {},
      transcriptLoaded: {},
      sending: {},
      busyLabel: {},
      turnStartedAt: {},
      usage: {},
      gitStates: {},
      gitBlocked: {},
      prStates: {},
      prChecks: {},
      prComments: {},
      prSets: {},
      gitShortstats: {},
      composerSeeds: {},
      composerDrafts: {},
      delegations: {},
      delegationNotices: {},
      autopilot: {},
      autopilotLog: {},
      unseenResults: {},
      rightPanelTabs: {},
      offSidebarAgents: {},
      backgroundTasks: {},
      codeUndo: {},
      folderChangeWaiting: {},
      editorDrafts,
    }) as unknown as AppState;

  it("go with the agent, on its host alone: a recycled id opens no file onto old edits", () => {
    const mine = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a1", "a.ts");
    const sameIdElsewhere = editorDraftKey("studio", "a1", "a.ts");
    const neighbour = editorDraftKey(LOCAL_ENVIRONMENT_ID, "a2", "a.ts");
    const patch = dropAgentEntries(
      stateWith({ [mine]: "x", [sameIdElsewhere]: "y", [neighbour]: "z" }),
      "a1",
      LOCAL_ENVIRONMENT_ID,
    );
    expect(patch.editorDrafts).toEqual({ [sameIdElsewhere]: "y", [neighbour]: "z" });
  });
});
