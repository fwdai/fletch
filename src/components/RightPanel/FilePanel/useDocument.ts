import { useEffect, useRef, useState, useSyncExternalStore } from "react";
import type { CheckoutFileContents, DiffBaseMode } from "@/api";
import { useEngine } from "@/api/engine";
import { openDocument } from "./document";

/** The document over `path` (`document.ts`), for an editor to draw and drive.
 *  Mount once per file: the document is the agent's and path's of the first
 *  render. It may be older than this editor — one kept from before, with
 *  edits still unsaved — in which case `loaded` is not what is shown. */
export function useDocument({
  agentId,
  path,
  loaded,
  diffBase,
  treeSignal,
  onReload,
}: {
  agentId: string;
  path: string;
  loaded: CheckoutFileContents;
  diffBase: DiffBaseMode;
  /** Moves whenever the file may read differently on disk. */
  treeSignal: string;
  /** Load the file afresh, in a new editor. */
  onReload: () => void;
}) {
  const { api } = useEngine();
  const [doc] = useState(() => openDocument(api, agentId, path, loaded));
  const view = useSyncExternalStore(doc.subscribe, doc.getView);

  const reload = useRef(onReload);
  reload.current = onReload;
  useEffect(() => doc.attach(diffBase, () => reload.current()), [doc, diffBase]);

  // The tree moved: look again. Not on mount — attaching sees to that.
  const seen = useRef(treeSignal);
  useEffect(() => {
    if (seen.current === treeSignal) return;
    seen.current = treeSignal;
    void doc.reconcile();
  }, [doc, treeSignal]);

  return {
    ...view,
    edit: doc.edit,
    flush: doc.flush,
    keepMine: doc.keepMine,
    replaceWith: doc.replaceWith,
    /** Resolve a conflict for the disk: drop the buffer and load the file again. */
    discardAndReload: () => {
      doc.discard();
      reload.current();
    },
  };
}
