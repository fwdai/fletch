import { useCallback } from "react";
import { useAppStore } from "@/store";
import type { RightPanelTab } from "@/store/types";

/** Show one of the right panel's tabs for `agentId`, opening the panel if it
 *  is hidden — the way the title bar's git popover opens the Git tab. */
export function useOpenRightTab(agentId: string): (tab: RightPanelTab) => void {
  const rightCollapsed = useAppStore((s) => s.rightCollapsed);
  const toggleRight = useAppStore((s) => s.toggleRight);
  const setRightPanelTab = useAppStore((s) => s.setRightPanelTab);
  return useCallback(
    (tab: RightPanelTab) => {
      setRightPanelTab(agentId, tab);
      if (rightCollapsed) toggleRight();
    },
    [agentId, rightCollapsed, setRightPanelTab, toggleRight],
  );
}
