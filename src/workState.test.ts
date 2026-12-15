import { describe, expect, it } from "vitest";
import type { AgentRecord } from "@/api";
import type { AppState } from "@/store";
import { agentWorkState, type WorkInput, workState } from "./workState";

const at = (over: Partial<WorkInput>): WorkInput => ({
  busy: false,
  asking: false,
  failed: false,
  unseen: false,
  building: false,
  pr: null,
  ...over,
});

describe("workState", () => {
  it("is working mid-turn", () => {
    expect(workState(at({ busy: true }))).toBe("working");
  });

  it("needs the user when it asks, even though the turn is still open", () => {
    expect(workState(at({ busy: true, asking: true }))).toBe("needs-you");
  });

  it("needs the user when it failed, whatever it had opened", () => {
    expect(workState(at({ failed: true, pr: "open" }))).toBe("needs-you");
  });

  it("is ready to check with an open pull request, read or not", () => {
    expect(workState(at({ pr: "open" }))).toBe("ready");
    expect(workState(at({ pr: "open", unseen: true }))).toBe("ready");
  });

  it("goes back to working when a turn starts on an open pull request", () => {
    expect(workState(at({ pr: "open", busy: true }))).toBe("working");
  });

  it("is shipped once the pull request merged", () => {
    expect(workState(at({ pr: "merged" }))).toBe("shipped");
  });

  it("needs the user after a turn nobody has read", () => {
    expect(workState(at({ unseen: true }))).toBe("needs-you");
  });

  it("needs the user when the queue's build ended a turn without a pull request", () => {
    expect(workState(at({ building: true }))).toBe("needs-you");
  });

  it("is idle when read with nothing open, or its pull request was closed", () => {
    expect(workState(at({}))).toBe("idle");
    expect(workState(at({ pr: "closed" }))).toBe("idle");
  });
});

describe("agentWorkState", () => {
  const agent = (over: Partial<AgentRecord>) =>
    ({ id: "a1", status: "idle", repos: [{}], ...over }) as AgentRecord;
  const merged = { pr_number: 7, pr_state: "merged", pr_url: "", pr_title: "" };
  const store = (over: Partial<AppState>, held?: AgentRecord): AppState =>
    ({
      workspace: { agents: held ? [held] : [] },
      offSidebarAgents: {},
      prStates: {},
      pendingToolUse: {},
      unseenResults: {},
      turnStartedAt: {},
      sending: {},
      ...over,
    }) as unknown as AppState;

  it("falls back to the record's pull request for a checkout never read", () => {
    const a = agent({ repos: [merged] as AgentRecord["repos"] });
    expect(agentWorkState(store({}, a), a)).toBe("shipped");
  });

  it("takes the host's word that there is no pull request over an older snapshot", () => {
    const a = agent({ repos: [merged] as AgentRecord["repos"] });
    expect(agentWorkState(store({ prStates: { a1: null } }, a), a)).toBe("idle");
  });

  it("reads the store's record, not the caller's older one", () => {
    const stale = agent({ status: "idle" });
    expect(agentWorkState(store({}, agent({ status: "error" })), stale)).toBe("needs-you");
    const recovered = agent({ status: "error" });
    expect(agentWorkState(store({}, agent({ status: "idle" })), recovered)).toBe("idle");
  });
});
