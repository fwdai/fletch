import { useEffect, useState } from "react";
import type { CheckoutFileContents, DiffBaseMode } from "@/api";
import { useEngine } from "@/api/engine";
import { useAppStore } from "@/store";
import { checkoutAtRest } from "@/store/git";

/** Settles once nothing this app started is changing the agent's checkouts
 *  ([`checkoutAtRest`]) — at once when nothing is. */
function whenAtRest(hostId: string, agentId: string): Promise<void> {
  const atRest = () => checkoutAtRest(useAppStore.getState(), hostId, agentId);
  if (atRest()) return Promise.resolve();
  return new Promise((resolve) => {
    const stop = useAppStore.subscribe(() => {
      if (!atRest()) return;
      stop();
      resolve();
    });
  });
}

/** Read one checkout file. `contents` is null until the read of this agent,
 *  path and base settles, and stays null when it fails (`error`). The read
 *  waits for the tree to be at rest: issued under a stash, a branch switch or
 *  a save still on its way, it would come back with the file as it was
 *  before, and an editor opened on that would write it back. `dep` lets the
 *  caller force a re-read (e.g. when the file's revision moves), which keeps
 *  the current contents until the new ones land. */
export function useCheckoutFile(agentId: string, path: string, base?: DiffBaseMode, dep?: string) {
  const { api, hostId } = useEngine();
  const key = `${agentId}\n${base ?? ""}\n${path}`;
  const [state, setState] = useState<{ key: string; contents: CheckoutFileContents | null }>();

  // biome-ignore lint/correctness/useExhaustiveDependencies: `dep` is the caller's re-read trigger
  useEffect(() => {
    let cancelled = false;
    whenAtRest(hostId, agentId)
      .then(() => (cancelled ? null : api.readCheckoutFile(agentId, path, base)))
      .then((contents) => {
        if (!cancelled) setState({ key, contents });
      })
      .catch(() => {
        if (!cancelled) setState({ key, contents: null });
      });
    return () => {
      cancelled = true;
    };
  }, [agentId, path, base, dep, key, api, hostId]);

  const current = state?.key === key ? state : undefined;
  return {
    contents: current?.contents ?? null,
    error: current !== undefined && current.contents === null,
  };
}
