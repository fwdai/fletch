import { Fragment } from "react";
import { Icon } from "@/components/Icon";
import { ProjectIcon } from "@/components/ProjectIcon";
import { CountUp, Stat } from "@/components/Stats";
import { useAppStore } from "@/store";
import type { WorkSummary } from "./select";

/** The pipeline's stages in the direction work moves through them, named in
 *  the board's words: "being built" is the in-motion rail's, "in review" and
 *  "queued" are the cards' state chips. */
const STAGES: { key: "building" | "inReview" | "queued"; label: string }[] = [
  { key: "building", label: "being built" },
  { key: "inReview", label: "in review" },
  { key: "queued", label: "queued" },
];

/** One project's line in Home's work section: its counts, and a door to its
 *  board. A stage with nothing in it is left out rather than shown as 0. */
export function ProjectRow({ work }: { work: WorkSummary }) {
  const openRoadmap = useAppStore((s) => s.openRoadmap);
  const project = useAppStore((s) => s.workspace?.projects.find((p) => p.path === work.repoPath));
  const stages = STAGES.filter((s) => work[s.key] > 0);

  return (
    <button
      type="button"
      className="home-card home-work-row"
      title="Open roadmap"
      onClick={() => openRoadmap(work.repoPath, "board")}
    >
      <ProjectIcon project={project ?? { name: work.name }} size={16} />
      <span className="home-work-name truncate">{work.name}</span>
      <span className="stat-row text-sm">
        {stages.map((s, i) => (
          <Fragment key={s.key}>
            {i > 0 && <span className="stat-sep" />}
            <Stat label={s.label}>
              <CountUp value={work[s.key]} />
            </Stat>
          </Fragment>
        ))}
      </span>
      <Icon name="arrowR" size={15} className="home-card-arrow" />
    </button>
  );
}
