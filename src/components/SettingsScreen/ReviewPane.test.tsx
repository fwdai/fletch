// @vitest-environment happy-dom
import { beforeEach, describe, expect, it } from "vitest";
import type { CustomAgent } from "@/storage/customAgents";
import { useAppStore } from "@/store";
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

// With a host paired: SettingsHost.test.tsx, through the Settings screen.
describe("Settings › Review", () => {
  beforeEach(() => {
    useAppStore.setState(useAppStore.getInitialState(), true);
  });

  it("names the built-in reviewer when no custom agent reviews, and offers to customize it", () => {
    render(<ReviewPane />);
    expect(screen.getByText(/^The built-in reviewer, on the same provider/)).toBeTruthy();
    expect(screen.getByText("Customize the reviewer")).toBeTruthy();
    expect(screen.getByRole("button", { name: /Create Reviewer/ })).toBeTruthy();
    expect(screen.queryByText(/No reviewer yet/)).toBeNull();
    expect(screen.queryByText(/Waits for a reviewer/)).toBeNull();
    // Nothing to say about hosts while none is paired.
    expect(screen.queryByText(/This Mac's/)).toBeNull();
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
});
