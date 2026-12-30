// @vitest-environment happy-dom
// The Preview panel around its terminal: saying when a project has nothing to
// start, and where to set that.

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
import { useAppStore } from "@/store";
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

describe("RunPanel · what was detected only counts for the checkout as it could be read", () => {
  const asleep = () =>
    useAppStore.setState({
      boxStates: { a1: { agent_id: "a1", phase: "stopped", reason: null } },
    } as never);
  const awake = () =>
    act(() =>
      useAppStore.setState({
        boxStates: { a1: { agent_id: "a1", phase: "running", reason: null } },
      } as never),
    );

  it("looks again when the VM wakes, and finds the command it could not read before", async () => {
    asleep();
    await open();
    // Stopped: the VM's own hint, not a claim about the project.
    expect(screen.queryByText(HINT)).toBeNull();
    expect(screen.getByText(/is stopped/)).toBeTruthy();
    expect(api.detectRunConfig).toHaveBeenCalledTimes(1);

    api.detectRunConfig.mockResolvedValue([node]);
    awake();
    // Not before the fresh detection has answered, and not after.
    expect(screen.queryByText(HINT)).toBeNull();
    await settle();
    expect(api.detectRunConfig).toHaveBeenCalledTimes(2);
    expect(screen.queryByText(HINT)).toBeNull();
  });

  it("says nothing to preview once the woken VM has been read and has nothing", async () => {
    asleep();
    await open();
    awake();
    expect(screen.queryByText(HINT)).toBeNull();
    await settle();
    expect(screen.getByText(HINT)).toBeTruthy();
  });

  it("says nothing when the detection itself failed", async () => {
    api.detectRunConfig.mockRejectedValue(new Error("unreadable"));
    vi.spyOn(console, "error").mockImplementation(() => {});
    await open();
    expect(screen.queryByText(HINT)).toBeNull();
  });

  it("says nothing when the run settings could not be read", async () => {
    api.getProjectSettings.mockRejectedValue(new Error("db locked"));
    await open();
    expect(screen.queryByText(HINT)).toBeNull();
  });
});
