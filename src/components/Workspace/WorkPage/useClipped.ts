import { type RefObject, useLayoutEffect, useState } from "react";

/** Whether `ref`'s content runs past its clamp. Only layout knows, so it is
 *  measured while `clamped`, and again whenever the box resizes. */
export function useClipped(ref: RefObject<HTMLElement | null>, clamped: boolean): boolean {
  const [clipped, setClipped] = useState(false);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el || !clamped) return;
    const measure = () => setClipped(el.scrollHeight > el.clientHeight + 1);
    measure();
    if (typeof ResizeObserver === "undefined") return;
    const ro = new ResizeObserver(measure);
    ro.observe(el);
    return () => ro.disconnect();
  }, [ref, clamped]);
  return clipped;
}
