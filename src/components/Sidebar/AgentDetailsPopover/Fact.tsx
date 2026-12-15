import type { ReactNode } from "react";

/** One fact on the details card: what it is, then its value in mono, a text
 *  value's whole on hover where the card cuts it short. `tip` itemizes a value
 *  that only counts (sub-agents). */
export function Fact({
  label,
  tip,
  children,
}: {
  label: string;
  tip?: string;
  children: ReactNode;
}) {
  return (
    <div className="st-row">
      <span className="st-k">{label}</span>
      <span
        className={tip ? "st-v tip" : "st-v"}
        data-tip={tip}
        title={typeof children === "string" ? children : undefined}
      >
        {children}
      </span>
    </div>
  );
}
