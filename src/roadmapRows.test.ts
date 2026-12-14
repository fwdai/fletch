// Which roadmap item an agent is working: the row stamped with it, and when
// several are, the one not yet done, newest first.

import { describe, expect, it } from "vitest";
import type { RoadmapItem } from "@/api";
import { itemsByAgent } from "./roadmapRows";

function item(over: Partial<RoadmapItem> & { id: string }): RoadmapItem {
  return {
    project_id: "p1",
    code: `FLT-${over.id}`,
    title: `Item ${over.id}`,
    why: "",
    horizon: "now",
    status: "active",
    rank: 1,
    area: null,
    source: "user",
    accept: [],
    deps: [],
    agent_id: null,
    workflow_def_id: null,
    run_id: null,
    pr_url: null,
    pr_number: null,
    hold_reason: null,
    held_by: null,
    held_at: null,
    close_reason: null,
    issue_url: null,
    kind: null,
    triage: null,
    from_item: null,
    created_at: 0,
    updated_at: 0,
    ...over,
  };
}

const codeOf = (rows: RoadmapItem[], agentId: string) => itemsByAgent(rows).get(agentId)?.code;

describe("itemsByAgent", () => {
  it("names the row stamped with each agent, and no agent no row names", () => {
    const rows = [
      item({ id: "1", agent_id: "fuji" }),
      item({ id: "2", status: "open", agent_id: "etna" }),
      item({ id: "3", status: "queued" }),
    ];
    const byAgent = itemsByAgent(rows);
    expect(byAgent.get("fuji")?.code).toBe("FLT-1");
    expect(byAgent.get("etna")?.code).toBe("FLT-2");
    expect(byAgent.get("ad-hoc")).toBeUndefined();
    expect(byAgent.size).toBe(2);
  });

  it("keeps naming an item through review and after it ships", () => {
    expect(codeOf([item({ id: "1", status: "in_review", agent_id: "fuji" })], "fuji")).toBe(
      "FLT-1",
    );
    expect(codeOf([item({ id: "1", status: "done", agent_id: "fuji" })], "fuji")).toBe("FLT-1");
  });

  it("prefers the item not yet done over a done one, newer or not", () => {
    const rows = [
      item({ id: "1", status: "open", agent_id: "fuji", updated_at: 10 }),
      item({ id: "2", status: "done", agent_id: "fuji", updated_at: 20 }),
    ];
    expect(codeOf(rows, "fuji")).toBe("FLT-1");
    expect(codeOf([...rows].reverse(), "fuji")).toBe("FLT-1");
  });

  it("among equals, prefers the one stamped last", () => {
    const done = [
      item({ id: "1", status: "done", agent_id: "fuji", updated_at: 10 }),
      item({ id: "2", status: "done", agent_id: "fuji", updated_at: 30 }),
      item({ id: "3", status: "done", agent_id: "fuji", updated_at: 20 }),
    ];
    expect(codeOf(done, "fuji")).toBe("FLT-2");

    const live = [
      item({ id: "1", status: "open", agent_id: "fuji", updated_at: 30 }),
      item({ id: "2", status: "active", agent_id: "fuji", updated_at: 10 }),
    ];
    expect(codeOf(live, "fuji")).toBe("FLT-1");
  });
});
