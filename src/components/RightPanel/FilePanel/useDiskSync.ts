import { useEffect, useRef, useState } from "react";
import type { CheckoutFileContents, DiffBaseMode } from "@/api";
import { useEngine } from "@/api/engine";
import { useAppStore } from "@/store";
import { editorsReleased, trackEditor } from "@/store/openEditors";

export type SaveState = "idle" | "saving" | "saved" | "error";

/** How long after the last keystroke the buffer is written. */
const AUTOSAVE_MS = 600;

/** An editor's buffer kept honest with the file under it.
 *
 *  The buffer is a copy, and the file is not the editor's alone: the agent
 *  writes it, and a stash, a pull or a branch switch replaces it. So the hook
 *  tracks `disk`, the text it last saw there or put there, and holds to two
 *  rules:
 *
 *  - it never writes over content it has not seen: every save reads the file
 *    first, and a file that no longer reads as `disk` is not written;
 *  - when the tree may have moved (`treeSignal` changed, or a tree operation
 *    ended — `store/openEditors`) it reads the file again. A buffer with no
 *    edits of its own takes the new content; one with edits keeps them and
 *    stops saving (`conflict`) until the user picks a side.
 *
 *  Saves and re-reads run one at a time, in order, so no decision is made on
 *  a read that a write has since overtaken. Mount once per file: the target
 *  is the agent and path of the first render. */
export function useDiskSync({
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
  /** Load the file afresh, dropping this editor and its buffer. */
  onReload: () => void;
}) {
  const { api } = useEngine();
  // The contents the editor shows markers and "the agent's version" from:
  // what was loaded, until the tree moves under a clean buffer.
  const [file, setFile] = useState(loaded);
  const [value, setValue] = useState(loaded.text);
  const [saveState, setSaveState] = useState<SaveState>("idle");
  const [conflict, setConflict] = useState(false);

  const target = useRef({ agentId, path, diffBase, api }).current;
  const disk = useRef(loaded.text);
  const buffer = useRef(loaded.text);
  const conflicted = useRef(false);
  const abandoned = useRef(false);
  const mounted = useRef(true);
  const timer = useRef<ReturnType<typeof setTimeout> | null>(null);
  const queue = useRef<Promise<void>>(Promise.resolve());
  const rereadWaiting = useRef(false);
  const reload = useRef(onReload);
  reload.current = onReload;

  const cancelTimer = () => {
    if (timer.current) clearTimeout(timer.current);
    timer.current = null;
  };

  /** One job at a time, in the order asked for; a job never rejects. */
  const enqueue = (job: () => Promise<void>): Promise<void> => {
    queue.current = queue.current.then(job).catch(() => {});
    return queue.current;
  };

  /** The file as it is on disk now, or null when it can't be read. */
  const read = (): Promise<CheckoutFileContents | null> =>
    target.api.readCheckoutFile(target.agentId, target.path, target.diffBase).catch(() => null);

  /** The file moved under edits of the buffer's own: keep them, stop saving. */
  const flagConflict = () => {
    conflicted.current = true;
    if (mounted.current) {
      setConflict(true);
      setSaveState("idle");
    } else {
      // Nobody is left to pick a side, and writing would undo whatever moved
      // the file.
      useAppStore
        .getState()
        .setLastError(`Your edits to ${target.path} were not saved: the file changed on disk.`);
    }
  };

  const save = async () => {
    if (conflicted.current || abandoned.current || buffer.current === disk.current) return;
    if (mounted.current) setSaveState("saving");
    await editorsReleased(target.agentId);
    const now = await read();
    if (abandoned.current) return;
    if (now?.text !== disk.current) return flagConflict();
    const text = buffer.current;
    try {
      await target.api.writeCheckoutFile(target.agentId, target.path, text);
      disk.current = text;
      // Only settle to "saved" if no newer keystroke landed mid-write.
      if (mounted.current) setSaveState(buffer.current === text ? "saved" : "saving");
    } catch (e) {
      if (mounted.current) setSaveState("error");
      else useAppStore.getState().setLastError(`Couldn't save ${target.path}: ${String(e)}`);
    }
  };

  /** Write the buffer now if it has unsaved edits. */
  const flush = () => {
    cancelTimer();
    return enqueue(save);
  };

  /** Read the file again. One waiting re-read stands for every reason to
   *  look that arrives before it runs. */
  const reconcile = () => {
    if (rereadWaiting.current) return queue.current;
    rereadWaiting.current = true;
    return enqueue(async () => {
      rereadWaiting.current = false;
      if (!mounted.current || conflicted.current) return;
      await editorsReleased(target.agentId);
      const now = await read();
      if (!mounted.current || now?.text === disk.current) return;
      if (buffer.current !== disk.current) return flagConflict();
      // Nothing of the buffer's own to lose. What can still be edited is
      // taken in place; anything else (gone, binary, too large) is the
      // loader's to show.
      if (!now || now.binary || now.too_large) return reload.current();
      disk.current = now.text;
      buffer.current = now.text;
      setFile(now);
      setValue(now.text);
      setSaveState("idle");
    });
  };

  /** Save a beat after the last keystroke. */
  const scheduleSave = () => {
    setSaveState("saving");
    cancelTimer();
    timer.current = setTimeout(() => void flush(), AUTOSAVE_MS);
  };

  const edit = (next: string) => {
    buffer.current = next;
    setValue(next);
    // A conflicted buffer keeps what is typed; it is saved once a side is picked.
    if (conflicted.current) return;
    scheduleSave();
  };

  /** The user's own overwrite of the file: put on disk whatever `text()` is
   *  once the write's turn comes, unchecked — their explicit choice, where a
   *  save would stop at a file it has not seen. False when the write failed.
   *
   *  What was typed while it ran is never taken back: `settled` is told the
   *  text written, and the buffer is only ever replaced by the caller that
   *  finds it as it left it. Edits past the written text are saved the usual
   *  way. */
  const writeOver = (text: () => string, settled: (written: string) => void): Promise<boolean> => {
    cancelTimer();
    let ok = false;
    return enqueue(async () => {
      if (mounted.current) setSaveState("saving");
      try {
        await editorsReleased(target.agentId);
        const written = text();
        await target.api.writeCheckoutFile(target.agentId, target.path, written);
        disk.current = written;
        conflicted.current = false;
        settled(written);
        if (mounted.current) {
          setConflict(false);
          if (buffer.current === written) setSaveState("idle");
          else scheduleSave();
        }
        ok = true;
      } catch {
        if (mounted.current) setSaveState("error");
      }
    }).then(() => ok);
  };

  /** Resolve a conflict for the buffer: write it over what is on disk. */
  const keepMine = () =>
    writeOver(
      () => buffer.current,
      () => {},
    );

  /** Replace the file and the buffer with `text` (Revert). Typing since the
   *  request is the newer wish: the buffer then stays, and is saved. */
  const replaceWith = (text: string) => {
    const asked = buffer.current;
    return writeOver(
      () => text,
      () => {
        if (buffer.current !== asked) return;
        buffer.current = text;
        if (mounted.current) setValue(text);
      },
    );
  };

  /** Resolve a conflict for the disk: drop the buffer and load the file again. */
  const discardAndReload = () => {
    cancelTimer();
    abandoned.current = true;
    reload.current();
  };

  // The latest closures, for callers that outlive a render (the registry, the
  // unmount).
  const live = useRef({ flush, reconcile });
  live.current = { flush, reconcile };

  // biome-ignore lint/correctness/useExhaustiveDependencies: `target` is fixed at mount
  useEffect(() => {
    mounted.current = true;
    const untrack = trackEditor(target.agentId, {
      flush: () => live.current.flush(),
      reconcile: () => void live.current.reconcile(),
    });
    return () => {
      mounted.current = false;
      untrack();
      // An edit mid-debounce is saved on the way out, under the same rule.
      if (conflicted.current && buffer.current !== disk.current && !abandoned.current) {
        useAppStore
          .getState()
          .setLastError(`Your edits to ${target.path} were not saved: the file changed on disk.`);
      }
      void live.current.flush();
    };
  }, []);

  // The tree moved: look again. Not on mount — the contents were just read.
  const seen = useRef(treeSignal);
  useEffect(() => {
    if (seen.current === treeSignal) return;
    seen.current = treeSignal;
    void live.current.reconcile();
  }, [treeSignal]);

  // Let the "Saved" tick fade back to idle.
  useEffect(() => {
    if (saveState !== "saved") return;
    const t = setTimeout(() => setSaveState("idle"), 1300);
    return () => clearTimeout(t);
  }, [saveState]);

  return {
    file,
    value,
    saveState,
    /** The file changed on disk under edits of the buffer's own. */
    conflict,
    edit,
    flush,
    keepMine,
    replaceWith,
    discardAndReload,
  };
}
