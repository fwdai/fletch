import { Icon } from "@/components/Icon";
import { IconButton } from "@/components/ui/IconButton";
import { formatBytes } from "@/util/format";
import { SetGroup, SetHead, SetRow } from "../primitives";
import { StorageRow } from "./StorageRow";
import { type MeasuredItem, useStorage } from "./useStorage";

/** An item this small is a workspace that runs elsewhere, or a project with
 *  nothing kept yet: not worth a row. */
const WORTH_A_ROW_BYTES = 1_000_000;

/** Measured items first, the largest of their own first; then the rest in
 *  the order they will be measured. */
function largestFirst(items: MeasuredItem[]): MeasuredItem[] {
  const own = (item: MeasuredItem) =>
    item.held && item.held !== "failed" ? item.held.ownBytes : -1;
  return [...items].sort((a, b) => own(b) - own(a));
}

const worthARow = (item: MeasuredItem) =>
  item.held === null || item.held === "failed" || item.held.allocatedBytes >= WORTH_A_ROW_BYTES;

/** Settings › Storage: what Fletch keeps on this Mac's disk, workspace by
 *  workspace. Read-only, and This Mac's whichever host the window shows. */
export function StoragePane() {
  const { volume, items, measuring, failed, refresh } = useStorage();
  const projectName = new Map(
    items.filter((item) => item.kind === "project").map((item) => [item.id, item.name]),
  );
  const workspaces = largestFirst(items.filter((item) => item.kind === "workspace")).filter(
    worthARow,
  );
  const projects = largestFirst(items.filter((item) => item.kind === "project")).filter(worthARow);

  return (
    <div className="set-pane">
      <SetHead
        eyebrow="Settings · Storage"
        title="Storage"
        desc="What Fletch keeps on this Mac's disk."
        actions={
          <>
            {measuring && <span className="set-checked mono text-xs">Measuring…</span>}
            <IconButton
              tip="Measure again"
              aria-label="Measure again"
              onClick={refresh}
              disabled={measuring}
            >
              <Icon name="refresh" />
            </IconButton>
          </>
        }
      />

      <SetGroup label="This Mac">
        <SetRow title="Free space" sub={failed ? "Could not read this Mac's storage." : undefined}>
          {volume && (
            <span className="set-storage-own mono text-sm">
              {formatBytes(volume.freeBytes)} of {formatBytes(volume.totalBytes)}
            </span>
          )}
        </SetRow>
      </SetGroup>

      {!failed && (
        <>
          <SetGroup
            label="Workspaces"
            sub="What archiving each one frees. Build output it shares goes only when every workspace holding it does."
          >
            {workspaces.map((item) => (
              <StorageRow key={item.id} item={item} sub={projectName.get(item.projectId)} />
            ))}
            {workspaces.length === 0 && !measuring && (
              <SetRow compact title="No workspaces on this Mac" />
            )}
          </SetGroup>

          <SetGroup
            label="Shared by project"
            sub="The build output new workspaces start from, and package downloads."
            last
          >
            {projects.map((item) => (
              <StorageRow key={item.id} item={item} />
            ))}
            {projects.length === 0 && !measuring && <SetRow compact title="Nothing shared yet" />}
          </SetGroup>
        </>
      )}
    </div>
  );
}
