import { useCallback } from "react";
import { useEngine } from "@/api/engine";
import { useAppStore } from "@/store";
import { gitActionOn, gitScopeKey } from "@/store/git";

/** Count a write the Code panel makes to the agent's checkout until it
 *  settles (`GitSlice.checkoutWrites`), so a git action on the workspace
 *  waits for it. Counted as it is issued, in the same tick: a click that
 *  blurs a rename and lands on a git action finds the write already there.
 *  Answers the write itself.
 *
 *  For the editor's saves, which are never issued under a git action: the
 *  editor and the actions are not on screen together, and a file opens only
 *  on a tree at rest. What can be — the explorer — goes through
 *  [`useCheckoutChange`]. */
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

/** A change to the checkout refused because a git action is moving its tree. */
export class GitBusy extends Error {}

/** Make a change to the agent's checkout from the explorer: a create, rename,
 *  copy or delete. The other half of [`useCheckoutWrite`]'s rule, so that
 *  neither side overtakes the other whichever starts first: while a git
 *  action runs on the agent's checkouts the change is not issued at all
 *  ([`GitBusy`]) — a rename under a stash or a branch switch would land in
 *  the wrong tree — and otherwise it is issued and counted in the same tick. */
export function useCheckoutChange(agentId: string) {
  const { hostId } = useEngine();
  const tracked = useCheckoutWrite(agentId);
  return useCallback(
    <T>(change: () => Promise<T>): Promise<T> => {
      const running = gitActionOn(useAppStore.getState(), hostId, agentId);
      if (running !== null) {
        return Promise.reject(
          new GitBusy(`Git is working on this checkout (${running}). Try again when it is done.`),
        );
      }
      return tracked(change());
    },
    [hostId, agentId, tracked],
  );
}
