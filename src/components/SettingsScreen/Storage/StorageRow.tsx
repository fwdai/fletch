import { formatBytes } from "@/util/format";
import { SetRow } from "../primitives";
import type { MeasuredItem } from "./useStorage";

/** One workspace or project store: what removing it frees, and beside it
 *  what it shares with others, which goes only when they all do. */
export function StorageRow({ item, sub }: { item: MeasuredItem; sub?: string }) {
  const { held } = item;
  return (
    <SetRow compact title={item.name} sub={sub}>
      {held === null && <span className="set-storage-note mono text-xs">Measuring…</span>}
      {held === "failed" && (
        <span className="set-storage-note mono text-xs">Could not measure</span>
      )}
      {held !== null && held !== "failed" && (
        <>
          {held.allocatedBytes > held.ownBytes && (
            <span className="set-storage-note mono text-xs">
              + {formatBytes(held.allocatedBytes - held.ownBytes)} shared
            </span>
          )}
          <span className="set-storage-own mono text-sm">{formatBytes(held.ownBytes)}</span>
        </>
      )}
    </SetRow>
  );
}
