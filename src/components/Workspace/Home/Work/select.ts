// Home/Work/select.ts — what each project has in its pipeline, derived. A pure
// function over the boards' rows (`useRoadmapRows`) and the workspace's
// projects: no store, no IPC, no React, so the folding, the counting and the
// order are unit-testable in isolation (select.test.ts) and the section is a
// thin renderer over this.
//
// Counts from the rows alone. Anything that needs more than a row — a run that
// has ended, a PR's merge gate — is the board's to say; this says how much is
// at each stage, and the row's click is the way to the detail.

import type { ProjectRef, RoadmapItem } from "@/api";
import type { BoardLoad } from "@/roadmapRows";
import { groupProjectRefs } from "@/util/projects";

/** One project's pipeline, by stage. */
export interface WorkSummary {
  projectId: string;
  /** The project's primary repo — what its board is keyed by. */
  repoPath: string;
  name: string;
  /** `active` rows that aren't held. The board's in-motion rail calls a held
   *  one "not moving" rather than "being built", and so does this count. */
  building: number;
  /** `in_review` rows: built, with a pull request waiting to merge. */
  inReview: number;
  /** `queued` rows, waiting for a slot. */
  queued: number;
}

/** Every project with anything in its pipeline, in the workspace's project
 *  order (the sidebar's), so a row never moves because a count changed.
 *
 *  Only boards that were read are summarized: one still loading, or whose read
 *  failed, is unknown rather than empty — and a failed one can still hold the
 *  odd row that arrived live, which would count as a partial board. A repo with
 *  no project row has no board at all. */
export function summarizeWork(
  rows: readonly RoadmapItem[],
  projects: readonly ProjectRef[],
  load: ReadonlyMap<string, BoardLoad>,
): WorkSummary[] {
  const byProject = new Map<string, WorkSummary>();
  for (const group of groupProjectRefs(projects)) {
    const primary = group.repos[0];
    if (!primary.project_id || load.get(primary.project_id) !== "loaded") continue;
    byProject.set(primary.project_id, {
      projectId: primary.project_id,
      repoPath: primary.path,
      name: group.name,
      building: 0,
      inReview: 0,
      queued: 0,
    });
  }

  for (const row of rows) {
    const summary = byProject.get(row.project_id);
    if (!summary) continue;
    if (row.status === "active" && !row.hold_reason) summary.building++;
    else if (row.status === "in_review") summary.inReview++;
    else if (row.status === "queued") summary.queued++;
  }

  return [...byProject.values()].filter((s) => s.building + s.inReview + s.queued > 0);
}
