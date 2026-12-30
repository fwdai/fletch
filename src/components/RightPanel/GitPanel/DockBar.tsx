import { Icon } from "@/components/Icon";
import { Mark } from "./Ladder";
import type { LadderRow } from "./ladderModel";

/** The git ladder folded to one line under the code: the row that matters now
 *  (`dockRow`), and the way into the lanes, the ladder and everything on it.
 *
 *  The line and the action button beneath it are about one lane — the one in
 *  view when the panel was folded. With several lanes (PRs, repos) the rows
 *  that say which are folded away, so the bar names it (`target`), to the eye
 *  and to a screen reader alike. */
export function DockBar({
  row,
  target,
  onOpen,
}: {
  row: LadderRow | null;
  /** The lane's name (`laneName`); absent when the workspace has one lane. */
  target?: string;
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
      aria-label={target ? `Show git details for ${target}` : "Show git details"}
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
      {target && (
        <span className="gd-target text-xs" title={`Git here is about ${target}`}>
          {target}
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
