import { describe, expect, it } from "vitest";
import type { ItemStatus, ProjectRef, RoadmapItem } from "@/api";
import type { BoardLoad } from "@/roadmapRows";
import { summarizeWork } from "./select";

// ── fixtures ──────────────────────────────────────────────────────────────────

function item(over: Partial<RoadmapItem> & { id: string }): RoadmapItem {
  return {
    project_id: "p1",
    code: `MCA-${over.id}`,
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

const project = (path: string, project_id: string, name = path.split("/").pop() ?? path) =>
  ({ path, name, project_id, label: null }) as ProjectRef;

/** Every listed project read. */
const loaded = (...ids: string[]) => new Map<string, BoardLoad>(ids.map((id) => [id, "loaded"]));

const acme = project("/w/acme", "p1", "Acme");
const relay = project("/w/relay", "p2", "Relay");

// ── counting ──────────────────────────────────────────────────────────────────

describe("summarizeWork — counts", () => {
  it("counts each stage per project, from the rows alone", () => {
    const rows = [
      item({ id: "a", status: "active" }),
      item({ id: "b", status: "active" }),
      item({ id: "c", status: "in_review" }),
      item({ id: "d", status: "queued" }),
      item({ id: "e", status: "queued" }),
      item({ id: "f", status: "queued" }),
      item({ id: "g", project_id: "p2", status: "in_review" }),
    ];
    expect(summarizeWork(rows, [acme, relay], loaded("p1", "p2"))).toEqual([
      { projectId: "p1", repoPath: "/w/acme", name: "Acme", building: 2, inReview: 1, queued: 3 },
      { projectId: "p2", repoPath: "/w/relay", name: "Relay", building: 0, inReview: 1, queued: 0 },
    ]);
  });

  it("doesn't count a held active row as being built", () => {
    // The board's rail calls it "not moving": nothing is spending tokens on it.
    const rows = [
      item({ id: "a", status: "active", hold_reason: "waiting on me" }),
      item({ id: "b", status: "active" }),
    ];
    expect(summarizeWork(rows, [acme], loaded("p1"))[0]).toMatchObject({ building: 1 });
  });

  it("ignores every status outside the pipeline", () => {
    const resting: ItemStatus[] = ["captured", "proposed", "open", "done", "rejected"];
    const rows = resting.map((status, i) => item({ id: `${i}`, status }));
    expect(summarizeWork(rows, [acme], loaded("p1"))).toEqual([]);
  });
});

// ── which projects ────────────────────────────────────────────────────────────

describe("summarizeWork — projects", () => {
  it("leaves out a project with nothing in its pipeline", () => {
    const rows = [item({ id: "a", project_id: "p2", status: "queued" })];
    expect(summarizeWork(rows, [acme, relay], loaded("p1", "p2")).map((s) => s.name)).toEqual([
      "Relay",
    ]);
  });

  it("keeps the workspace's project order, whatever the counts", () => {
    const rows = [
      item({ id: "a", project_id: "p1", status: "queued" }),
      item({ id: "b", project_id: "p2", status: "active" }),
      item({ id: "c", project_id: "p2", status: "active" }),
    ];
    expect(summarizeWork(rows, [acme, relay], loaded("p1", "p2")).map((s) => s.name)).toEqual([
      "Acme",
      "Relay",
    ]);
  });

  it("skips a board still loading or whose read failed — unknown is not empty", () => {
    // A failed board can still hold a row that arrived live; counting it would
    // pass a partial board off as the whole one.
    const rows = [
      item({ id: "a", project_id: "p1", status: "active" }),
      item({ id: "b", project_id: "p2", status: "active" }),
    ];
    const load = new Map<string, BoardLoad>([
      ["p1", "loading"],
      ["p2", "failed"],
    ]);
    expect(summarizeWork(rows, [acme, relay], load)).toEqual([]);
  });

  it("folds a multi-repo project into one summary on its primary repo", () => {
    const frontend = { ...project("/w/web", "p1", "Acme"), label: "Frontend" };
    const gateway = { ...project("/w/gateway", "p1", "Acme"), label: "Gateway" };
    const rows = [item({ id: "a", status: "queued" })];
    expect(summarizeWork(rows, [frontend, gateway], loaded("p1"))).toEqual([
      { projectId: "p1", repoPath: "/w/web", name: "Acme", building: 0, inReview: 0, queued: 1 },
    ]);
  });

  it("skips a repo with no project row — it has no board", () => {
    const rows = [item({ id: "a", project_id: "", status: "queued" })];
    expect(summarizeWork(rows, [project("/w/loose", "")], loaded(""))).toEqual([]);
  });
});
