import { beforeEach, describe, expect, it } from "vitest";
import { DEFAULT_FEATURES } from "@/storage/preferences";
import { LOCAL_ENVIRONMENT_ID, setEnvironmentsSource } from "./environments";
import { noteRunByUser, shouldStartPreview } from "./previewAutoStart";
import type { AppState } from "./types";

const HOST = LOCAL_ENVIRONMENT_ID;

/** A state in which a finished turn of `a1` starts its app; `over` breaks one
 *  of the reasons. */
const state = (over: Record<string, unknown> = {}) =>
  ({
    features: DEFAULT_FEATURES,
    activeEnvironmentId: HOST,
    selectedAgentId: "a1",
    workspace: { agents: [{ id: "a1", repos: [], status: "idle" }] },
    runs: {},
    ...over,
  }) as unknown as AppState;

beforeEach(() => {
  setEnvironmentsSource(() => ({
    activeEnvironmentId: HOST,
    environments: {
      [HOST]: { id: HOST, name: "This Mac", kind: "local", connection: "connected" },
    },
  }));
  noteRunByUser(HOST, "a1", false);
});

describe("shouldStartPreview", () => {
  it("starts the app of the workspace in front of the user", () => {
    expect(shouldStartPreview(state(), HOST, "a1")).toBe(true);
  });

  it("does not ask what the turn changed: this client is a poll behind the checkout", () => {
    // No git state at all for the agent, as right after a spawn.
    const blank = state({ gitShortstats: {}, gitStates: {} });
    expect(shouldStartPreview(blank, HOST, "a1")).toBe(true);
  });

  it("starts nothing for a workspace nobody is looking at", () => {
    expect(shouldStartPreview(state({ selectedAgentId: "a2" }), HOST, "a1")).toBe(false);
    expect(shouldStartPreview(state({ activeEnvironmentId: "studio" }), HOST, "a1")).toBe(false);
  });

  it.each([
    ["a roadmap or project settings", { projectScreen: { repoPath: "/r", view: "roadmap" } }],
    ["the settings screen", { settingsScreenOpen: true }],
    ["the usage report", { usageScreenOpen: true }],
    ["History", { historyOpen: true }],
    ["a workflow run", { selectedRunId: "run-1" }],
  ])("starts nothing while %s covers the workspace, though it stays selected", (_what, cover) => {
    expect(shouldStartPreview(state(cover), HOST, "a1")).toBe(false);
  });

  it("starts nothing with Preview switched off", () => {
    const off = state({ features: { ...DEFAULT_FEATURES, preview: false } });
    expect(shouldStartPreview(off, HOST, "a1")).toBe(false);
  });

  it.each(["setup", "running"])("leaves an app that is %s alone", (phase) => {
    expect(shouldStartPreview(state({ runs: { a1: { phase } } }), HOST, "a1")).toBe(false);
  });

  it("starts again an app that ran and stopped by itself", () => {
    const stopped = state({ runs: { a1: { phase: "stopped", last_error: "exit 1" } } });
    expect(shouldStartPreview(stopped, HOST, "a1")).toBe(true);
  });

  it("leaves an app the user stopped until they start it again", () => {
    noteRunByUser(HOST, "a1", true);
    expect(shouldStartPreview(state(), HOST, "a1")).toBe(false);
    // Another workspace's app is its own matter.
    const other = state({
      selectedAgentId: "a2",
      workspace: { agents: [{ id: "a2", repos: [], status: "idle" }] },
    });
    expect(shouldStartPreview(other, HOST, "a2")).toBe(true);
    noteRunByUser(HOST, "a1", false);
    expect(shouldStartPreview(state(), HOST, "a1")).toBe(true);
  });

  it("starts nothing for a chat with a purpose of its own, or an archived agent", () => {
    const pm = state({ workspace: { agents: [{ id: "a1", repos: [], purpose: "pm" }] } });
    expect(shouldStartPreview(pm, HOST, "a1")).toBe(false);
    const archived = state({
      workspace: { agents: [{ id: "a1", repos: [], archive: { archived_at: "t" } }] },
    });
    expect(shouldStartPreview(archived, HOST, "a1")).toBe(false);
    expect(shouldStartPreview(state({ workspace: { agents: [] } }), HOST, "a1")).toBe(false);
  });

  it("starts nothing on a host that cannot run the project's scripts", () => {
    setEnvironmentsSource(() => ({
      activeEnvironmentId: "studio",
      environments: {
        studio: {
          id: "studio",
          name: "Studio",
          kind: "remote",
          connection: "connected",
          protocol: { version: 9, ops: [], events: [], features: [] },
        },
      },
    }));
    expect(shouldStartPreview(state({ activeEnvironmentId: "studio" }), "studio", "a1")).toBe(
      false,
    );
  });
});
