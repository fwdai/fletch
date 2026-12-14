import { describe, expect, it } from "vitest";
import type { AppState } from "@/store";
import { builderState } from "./useBuilders";

function state(repos: { pr_number: number | null }[], status = "idle"): AppState {
  return {
    workspace: { agents: [{ id: "a1", status, repos }] },
    offSidebarAgents: {},
    pendingToolUse: {},
    turnStartedAt: {},
    sending: {},
  } as unknown as AppState;
}

describe("builderState", () => {
  it("reads a PR on the primary checkout as the item's PR", () => {
    expect(builderState(state([{ pr_number: 12 }, { pr_number: null }]), "a1")).toBe("pr");
  });

  it("leaves a build with a PR only in a secondary repo waiting", () => {
    expect(builderState(state([{ pr_number: null }, { pr_number: 12 }]), "a1")).toBe("waiting");
  });

  it("keeps a running build working whatever a secondary repo holds", () => {
    expect(builderState(state([{ pr_number: null }, { pr_number: 12 }], "running"), "a1")).toBe(
      "working",
    );
  });
});
