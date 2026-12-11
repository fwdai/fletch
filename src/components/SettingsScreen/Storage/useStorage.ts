import { useCallback, useEffect, useState } from "react";
import { api, type StorageHeld, type StorageItem, type StorageOverview } from "@/api";

/** An item and what it takes: `null` until it is measured, `"failed"` when it
 *  could not be. */
export interface MeasuredItem extends StorageItem {
  held: StorageHeld | "failed" | null;
}

const keyOf = (item: StorageItem) => `${item.kind}:${item.id}`;

/** The overview, then each item's size as it is measured. One item at a time:
 *  each is a walk of its files, and two walks only slow each other down. */
export function useStorage() {
  const [overview, setOverview] = useState<StorageOverview | null>(null);
  const [held, setHeld] = useState<Record<string, StorageHeld | "failed">>({});
  const [measuring, setMeasuring] = useState(true);
  const [failed, setFailed] = useState(false);
  const [run, setRun] = useState(0);

  // biome-ignore lint/correctness/useExhaustiveDependencies: `run` starts a new measurement.
  useEffect(() => {
    let stale = false;
    setOverview(null);
    setHeld({});
    setMeasuring(true);
    setFailed(false);
    void (async () => {
      const next = await api.storageOverview();
      if (stale) return;
      setOverview(next);
      for (const item of next.items) {
        const result = await api.measureStorage(item.kind, item.id).catch(() => "failed" as const);
        if (stale) return;
        setHeld((prev) => ({ ...prev, [keyOf(item)]: result }));
      }
      setMeasuring(false);
    })().catch(() => {
      if (stale) return;
      setFailed(true);
      setMeasuring(false);
    });
    return () => {
      stale = true;
    };
  }, [run]);

  const refresh = useCallback(() => setRun((n) => n + 1), []);
  const items: MeasuredItem[] = (overview?.items ?? []).map((item) => ({
    ...item,
    held: held[keyOf(item)] ?? null,
  }));

  return { volume: overview?.volume ?? null, items, measuring, failed, refresh };
}
