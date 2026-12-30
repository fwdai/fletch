import { useEffect, useState } from "react";
import type { CheckoutFileContents, DiffBaseMode } from "@/api";
import { useEngine } from "@/api/engine";
import { useAppStore } from "@/store";
import { gitScopeKey } from "@/store/git";

/** Settles once none of the file editor's writes to the agent's checkout is
 *  still on its way (`GitSlice.editorSaves`) — at once when none is. A read
 *  issued while one is can come back with the file as it was before it. */
function editorSavesSettled(scope: string): Promise<void> {
  const pending = () => (useAppStore.getState().editorSaves[scope] ?? 0) > 0;
  if (!pending()) return Promise.resolve();
  return new Promise((resolve) => {
    const stop = useAppStore.subscribe(() => {
      if (pending()) return;
      stop();
      resolve();
    });
  });
}

/** Read one checkout file. `contents` is null until the read of this agent,
 *  path and base settles, and stays null when it fails (`error`). The read
 *  waits for the editor's own writes to land first: an editor closing (a
 *  change of base remounts it) starts its last save as this read is asked
 *  for, and whoever opens the file next must see that save. `dep` lets
 *  the caller force a re-read (e.g. when the file's revision moves), which
 *  keeps the current contents until the new ones land. */
export function useCheckoutFile(agentId: string, path: string, base?: DiffBaseMode, dep?: string) {
  const { api, hostId } = useEngine();
  const key = `${agentId}\n${base ?? ""}\n${path}`;
  const [state, setState] = useState<{ key: string; contents: CheckoutFileContents | null }>();

  // biome-ignore lint/correctness/useExhaustiveDependencies: `dep` is the caller's re-read trigger
  useEffect(() => {
    let cancelled = false;
    editorSavesSettled(gitScopeKey(hostId, agentId))
      .then(() => api.readCheckoutFile(agentId, path, base))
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
