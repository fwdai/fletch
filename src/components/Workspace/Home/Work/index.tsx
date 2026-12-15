// Home's view of the work in motion: one row per project with anything in its
// pipeline, each a door to that project's board. Nothing in any pipeline means
// nothing to say, so the section renders nothing rather than an empty state —
// Home then reads as it does on a fresh workspace.
//
// The derivation is a pure selector (select.ts); this adds the subscription.
// Mounted only where the host drives a roadmap: elsewhere there are no boards
// to read, and none to open.

import { useMemo } from "react";
import type { ProjectRef } from "@/api";
import { useRoadmapRows } from "@/roadmapRows";
import { useAppStore } from "@/store";
import { ProjectRow } from "./ProjectRow";
import { summarizeWork } from "./select";

const NO_PROJECTS: readonly ProjectRef[] = [];

export function Work() {
  const projects = useAppStore((s) => s.workspace?.projects) ?? NO_PROJECTS;
  // One subscription for every board. The hook keys on the ids' contents, so
  // rebuilding the list each render resubscribes nothing.
  const { rows, load } = useRoadmapRows([
    ...new Set(projects.map((p) => p.project_id).filter(Boolean)),
  ]);
  const work = useMemo(() => summarizeWork(rows, projects, load), [rows, projects, load]);

  if (work.length === 0) return null;

  return (
    <div className="home-work">
      <span className="home-eyebrow">Work</span>
      {work.map((w) => (
        <ProjectRow key={w.projectId} work={w} />
      ))}
    </div>
  );
}
