import { useCallback } from "react";
import { useEngine } from "@/api/engine";
import { useAppStore } from "@/store";
import { gitScopeKey } from "@/store/git";

/** Count a write the Code panel makes to the agent's checkout — a save of the
 *  editor, a create, rename, copy or delete of the explorer — until it
 *  settles (`GitSlice.checkoutWrites`), so a git action on the workspace
 *  waits for it. Counted as it is issued, in the same tick: a click that
 *  blurs a rename and lands on a git action finds the write already there.
 *  Answers the write itself. */
export function useCheckoutWrite(agentId: string) {
  const { hostId } = useEngine();
  return useCallback(
    <T>(write: Promise<T>): Promise<T> => {
      useAppStore.getState().trackCheckoutWrite(gitScopeKey(hostId, agentId), write);
      return write;
    },
    [hostId, agentId],
  );
}
