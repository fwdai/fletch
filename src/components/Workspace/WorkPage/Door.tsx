import type { ReactNode } from "react";
import { Icon, type IconName } from "@/components/Icon";
import type { LadderRow } from "@/components/RightPanel/GitPanel/ladderModel";

/** One line of the doors list: what it is, a mono summary, and a chevron.
 *  It opens in place (`children`, shown while `open`) or elsewhere
 *  (`onClick` alone); with neither it is only a line. `tone` is the ladder
 *  row it reads, so a summary that wants attention takes that row's colour. */
export function Door({
  icon,
  name,
  summary,
  tone,
  open = false,
  onClick,
  children,
}: {
  icon: IconName;
  name: string;
  summary: ReactNode;
  tone?: LadderRow;
  open?: boolean;
  onClick?: () => void;
  children?: ReactNode;
}) {
  const inPlace = children !== undefined;
  const toned = tone?.mark === "attention" && tone.tone ? ` m-attention t-${tone.tone}` : "";
  return (
    <div className={open ? "wp-door is-open" : "wp-door"}>
      <button
        type="button"
        className={`wp-door-line${toned}`}
        aria-expanded={inPlace ? open : undefined}
        disabled={!onClick}
        onClick={onClick}
      >
        <Icon name={icon} size={15} className="wp-door-icon" />
        <span className="wp-door-name">{name}</span>
        <span className="wp-door-sum">{summary}</span>
        <Icon name={inPlace && open ? "chevD" : "chevR"} size={12} className="wp-door-go" />
      </button>
      {open && children}
    </div>
  );
}
