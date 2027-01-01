// @vitest-environment happy-dom
import { afterEach, beforeEach, describe, expect, it } from "vitest";
import type { Transport } from "@/api/transport";
import type { CustomAgent } from "@/storage/customAgents";
import { stopHost, useAppStore } from "@/store";
import { HostContext } from "@/store/hostScope";
import { render, screen } from "@/test/render";
import { ReviewPane } from "./ReviewPane";

const agent = (over: Partial<CustomAgent>): CustomAgent => ({
  id: "ca-1",
  name: "Reviewer",
  description: "",
  color: 25,
  base: "codex",
  model: null,
  effort: null,
  instructions: "",
  skillIds: [],
  mcpServerIds: [],
  created_at: 0,
  updated_at: 0,
  ...over,
});

const STUDIO = "studio";

const transport: Transport = {
  call: <T,>() => Promise.resolve(undefined as T),
  on: () => Promise.resolve(() => {}),
};

/** Pair a host that answers `review_start`, with or without the built-in
 *  reviewer, and render the pane scoped to it. */
function onPairedHost(features: string[]) {
  useAppStore.getState().upsertEnvironment({
    id: STUDIO,
    name: "Studio",
    kind: "remote",
    connection: "connected",
    transport,
    protocol: { version: 2, ops: ["review_start"], events: [], features },
  });
  return render(
    <HostContext.Provider value={STUDIO}>
      <ReviewPane />
    </HostContext.Provider>,
  );
}

describe("Settings › Review", () => {
  beforeEach(() => {
    useAppStore.setState(useAppStore.getInitialState(), true);
  });

  afterEach(async () => {
    await stopHost(STUDIO);
    useAppStore.getState().removeEnvironment(STUDIO);
  });

  it("names the built-in reviewer when no custom agent reviews, and offers to customize it", () => {
    render(<ReviewPane />);
    expect(screen.getByText(/^The built-in reviewer, on the same provider/)).toBeTruthy();
    expect(screen.getByText("Customize the reviewer")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Create Reviewer/ })).toBeTruthy();
    expect(screen.queryByText(/No reviewer yet/)).toBeNull();
    expect(screen.queryByText(/Waits for a reviewer/)).toBeNull();
  });

  it("names the custom agent that reviews once there is one", () => {
    useAppStore.setState({ customAgents: [agent({})] });
    render(<ReviewPane />);
    expect(screen.getByText("Reviewer reviews on codex.")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Edit brief/ })).toBeTruthy();
    expect(screen.queryByRole("button", { name: /Create Reviewer/ })).toBeNull();
  });

  it("falls back to the built-in reviewer when the picked agent is gone", () => {
    useAppStore.setState({ customAgents: [agent({ name: "Architect" })], reviewAgentId: "gone" });
    render(<ReviewPane />);
    expect(screen.getByText(/^The built-in reviewer, on the same provider/)).toBeTruthy();
  });

  it("names the built-in reviewer on a paired host that has it", () => {
    onPairedHost(["review_built_in"]);
    expect(screen.getByText(/^The built-in reviewer, on the same provider/)).toBeTruthy();
    expect(screen.queryByText(/No reviewer yet/)).toBeNull();
  });

  it("still asks for a reviewer on a paired host from before the built-in one", () => {
    onPairedHost([]);
    expect(screen.getByText(/^No reviewer yet\./)).toBeTruthy();
    expect(screen.getByText(/^Waits for a reviewer\./)).toBeTruthy();
    expect(screen.getByText("Create the Reviewer")).toBeTruthy();
    expect(screen.queryByText(/The built-in reviewer/)).toBeNull();
  });
});
