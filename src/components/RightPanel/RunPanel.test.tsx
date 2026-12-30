// @vitest-environment happy-dom
// The Preview panel around its terminal: saying when a project has nothing to
// start, and telling the auto-start that the user stopped the app themselves.

import { beforeEach, describe, expect, it, vi } from "vitest";

const { api } = vi.hoisted(() => ({
  api: {
    getProjectSettings: vi.fn(),
    detectRunConfig: vi.fn(),
    runStart: vi.fn(),
    runStop: vi.fn(),
    runState: vi.fn(),
  },
}));
vi.mock("@/api", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@/api")>();
  return { ...actual, api, onRunOutput: vi.fn(async () => () => {}) };
});
// The log view is a real terminal; nothing here is about its contents.
vi.mock("@/util/useXterm", () => ({ useXterm: () => ({ current: null }) }));

import type { AgentRecord, DetectedConfig } from "@/api";
import { DEFAULT_FEATURES } from "@/storage/preferences";
import { useAppStore } from "@/store";
import { LOCAL_ENVIRONMENT_ID, setEnvironmentsSource } from "@/store/environments";
import { shouldStartPreview } from "@/store/previewAutoStart";
import type { AppState } from "@/store/types";
import { act, fireEvent, render, screen } from "@/test/render";
import { RunPanel } from "./RunPanel";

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
const node: DetectedConfig = {
  ecosystem: "node",
  confidence: 1,
  rows: [{ id: "dev", group: "scripts", key: "Dev", value: "pnpm dev", source: "package.json" }],
} as DetectedConfig;

const HINT = /Nothing to preview yet/;
/** Let the settings and detection reads land. */
const settle = () => act(async () => {});
const open = async () => {
  const view = render(<RunPanel agent={agent} />);
  await settle();
  return view;
};

beforeEach(() => {
  useAppStore.setState(useAppStore.getInitialState(), true);
  for (const fn of Object.values(api)) fn.mockReset();
  api.getProjectSettings.mockResolvedValue({});
  api.detectRunConfig.mockResolvedValue([]);
  api.runStart.mockResolvedValue(undefined);
  api.runStop.mockResolvedValue(undefined);
});

describe("RunPanel · nothing to preview", () => {
  it("says so when no command was detected and none is set", async () => {
    await open();
    expect(screen.getByText(HINT)).toBeTruthy();
  });

  it("opens the project's run settings from there", async () => {
    const openProjectSettings = vi.fn();
    useAppStore.setState({ openProjectSettings });
    await open();
    fireEvent.click(screen.getByRole("button", { name: "Set one in project settings" }));
    expect(openProjectSettings).toHaveBeenCalledWith("/repos/acme", "run");
  });

  it("says nothing when a command was detected", async () => {
    api.detectRunConfig.mockResolvedValue([node]);
    await open();
    expect(screen.queryByText(HINT)).toBeNull();
  });

  it("says nothing when the project sets one, though none was detected", async () => {
    api.getProjectSettings.mockResolvedValue({ "run.dev": "make serve" });
    await open();
    expect(screen.queryByText(HINT)).toBeNull();
  });

  it("says nothing before it knows, or once the app has run", async () => {
    api.detectRunConfig.mockReturnValue(new Promise(() => {}));
    const pending = await open();
    expect(screen.queryByText(HINT)).toBeNull();
    pending.unmount();

    api.detectRunConfig.mockResolvedValue([]);
    useAppStore.setState({
      runs: {
        a1: {
          phase: "stopped",
          last_error: null,
          port: null,
          guest_port: null,
          ports: [],
          revision: 1,
        },
      },
    });
    await open();
    expect(screen.queryByText(HINT)).toBeNull();
  });
});

describe("RunPanel · an app stopped by hand stays stopped", () => {
  /** A state in which a finished turn would start a1's app. */
  const wouldStart = () =>
    shouldStartPreview(
      {
        ...useAppStore.getState(),
        features: DEFAULT_FEATURES,
        activeEnvironmentId: LOCAL_ENVIRONMENT_ID,
        selectedAgentId: "a1",
        workspace: { agents: [agent] },
        runs: {},
        gitShortstats: { a1: { file_count: 1 } },
      } as unknown as AppState,
      LOCAL_ENVIRONMENT_ID,
      "a1",
    );

  beforeEach(() => {
    setEnvironmentsSource(() => ({
      activeEnvironmentId: LOCAL_ENVIRONMENT_ID,
      environments: {
        [LOCAL_ENVIRONMENT_ID]: {
          id: LOCAL_ENVIRONMENT_ID,
          name: "This Mac",
          kind: "local",
          connection: "connected",
        },
      },
    }));
    api.detectRunConfig.mockResolvedValue([node]);
  });

  it("is not started again by the next turn, until it is started by hand", async () => {
    useAppStore.setState({
      runs: {
        a1: {
          phase: "running",
          last_error: null,
          port: 5173,
          guest_port: null,
          ports: [],
          revision: 1,
        },
      },
    });
    const { unmount } = await open();
    fireEvent.click(screen.getByRole("button", { name: "Stop" }));
    expect(api.runStop).toHaveBeenCalledWith("a1");
    expect(wouldStart()).toBe(false);
    unmount();

    useAppStore.setState({ runs: {} });
    await open();
    fireEvent.click(screen.getByRole("button", { name: "Start" }));
    expect(api.runStart).toHaveBeenCalledWith("a1");
    expect(wouldStart()).toBe(true);
  });
});
