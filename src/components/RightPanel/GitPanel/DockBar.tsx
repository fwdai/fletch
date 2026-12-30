import { Icon } from "@/components/Icon";
import { Mark } from "./Ladder";
import type { LadderRow } from "./ladderModel";

/** The git ladder folded to one line under the code: the row that matters now
 *  (`dockRow`), and the way into the lanes, the ladder and everything on it.
 *  In a multi-repo workspace it names the repo the line and the action button
 *  beneath it are about, since the lanes that say so are folded away. */
export function DockBar({
  row,
  repo,
  onOpen,
}: {
  row: LadderRow | null;
  repo?: string;
  onOpen: () => void;
}) {
  return (
    <button
      type="button"
      className={[
        "git-dock",
        "flex-center",
        row ? `m-${row.mark}` : "",
        row?.tone ? `t-${row.tone}` : "",
      ]
        .filter(Boolean)
        .join(" ")}
      aria-expanded={false}
      aria-label="Show git details"
      onClick={onOpen}
    >
      {row ? (
        <>
          <Mark row={row} />
          <span className="rg-title text-sm">{row.title}</span>
          <span className="rg-sum text-sm">{row.summary}</span>
        </>
      ) : (
        <>
          <Icon name="branch" size={12} />
          <span className="rg-title text-sm">Git</span>
        </>
      )}
      {repo && (
        <span className="gd-repo text-xs" title={`Git actions here apply to ${repo}`}>
          {repo}
        </span>
      )}
      <Icon name="chevU" size={10} className="gd-chev" />
    </button>
  );
}

/** The header of the unfolded git view: the way back to the code. */
export function DockHeader({ onClose }: { onClose: () => void }) {
  return (
    <button
      type="button"
      className="git-dock open flex-center"
      aria-expanded={true}
      aria-label="Hide git details"
      onClick={onClose}
    >
      <Icon name="branch" size={12} />
      <span className="rg-title text-sm">Git</span>
      <span className="gd-back text-xs">Back to code</span>
      <Icon name="chevD" size={10} className="gd-chev" />
    </button>
  );
}
