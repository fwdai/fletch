// The editors holding unsaved state over files of an agent's checkout, and
// the one rule between them and anything that reads or moves that working
// tree (a commit, a stash, a pull, a branch switch, a handoff to the agent):
//
//   the tree operation runs only once every edit is on disk — and not at all
//   when one cannot be put there; no editor writes while it runs; and every
//   editor looks at its file again once it is done.
//
// An editor's buffer is a private copy of a file. Left out of this, a commit
// misses the edit still waiting on its autosave, and a stash is undone by the
// next save of a buffer that predates it. An edit that could not be saved (the
// write failed, or the file changed under it) stops the operation: running it
// would publish, or bury, a tree the user is not looking at.
//
// What registers here is whatever holds the unsaved state, for as long as it
// holds any — a document outlives the editor that showed it (`FilePanel/
// document.ts`), so closing an editor never takes its pending save out of
// the rule.
//
// Module state rather than store state: these are callbacks into objects
// outside the store, nothing a selector reads, and a tree operation must
// reach them from outside React.

/** How an editor's attempt to put its buffer on disk ended. */
export type FlushOutcome =
  | { ok: true }
  /** `conflict`: the file changed under the edits, and the user has not yet
   *  picked a side. `failed`: the write itself was refused. */
  | { ok: false; path: string; why: "conflict" | "failed" };

export interface OpenEditor {
  /** Write the buffer if it has unsaved edits, and say how that ended. Never
   *  rejects. */
  flush: () => Promise<FlushOutcome>;
  /** The tree may have moved: read the file again. */
  reconcile: () => void;
  /** The checkout is gone (its agent archived or discarded): drop everything. */
  discard: () => void;
}

/** A tree operation was not run: an edit could not be put on disk first. */
export class UnsavedEditsError extends Error {
  constructor(readonly outcome: Extract<FlushOutcome, { ok: false }>) {
    super(
      outcome.why === "conflict"
        ? `Your edits to ${outcome.path} conflict with a change on disk. Open the file and choose Reload or Keep mine, then try again.`
        : `Your edits to ${outcome.path} could not be saved, so nothing was run. Open the file to retry or discard them.`,
    );
  }
  /** As the store shows errors (`String(e)`): the sentence alone. */
  override toString() {
    return this.message;
  }
}

const editors = new Map<string, Set<OpenEditor>>();
/** Tree operations in flight per agent, and whoever waits for the last to end. */
const holds = new Map<string, { count: number; waiters: (() => void)[] }>();

/** Register an editor over a file of `agentId`'s checkout. Returns the
 *  unregistration. */
export function trackEditor(agentId: string, editor: OpenEditor): () => void {
  let set = editors.get(agentId);
  if (!set) {
    set = new Set();
    editors.set(agentId, set);
  }
  set.add(editor);
  return () => {
    set.delete(editor);
    if (set.size === 0 && editors.get(agentId) === set) editors.delete(agentId);
  };
}

/** Settles when no tree operation holds `agentId`'s editors — at once when
 *  none does. An editor awaits it before every write. */
export function editorsReleased(agentId: string): Promise<void> {
  const hold = holds.get(agentId);
  if (!hold) return Promise.resolve();
  return new Promise((resolve) => hold.waiters.push(resolve));
}

/** Run `fn`, which reads or moves `agentId`'s working tree, under the rule
 *  above. Rejects with `UnsavedEditsError`, `fn` not run, when an edit could
 *  not be put on disk. Once `fn` runs, whatever it does — resolve, reject —
 *  the editors are released and told to look again. */
export async function withEditorsSettled<T>(agentId: string, fn: () => Promise<T>): Promise<T> {
  const outcomes = await Promise.all([...(editors.get(agentId) ?? [])].map((e) => e.flush()));
  const unsaved = outcomes.find((o) => !o.ok);
  if (unsaved && !unsaved.ok) throw new UnsavedEditsError(unsaved);

  const hold = holds.get(agentId) ?? { count: 0, waiters: [] };
  holds.set(agentId, hold);
  hold.count += 1;
  try {
    return await fn();
  } finally {
    hold.count -= 1;
    if (hold.count === 0) {
      holds.delete(agentId);
      for (const wake of hold.waiters) wake();
    }
    // Registered now, not when the operation began: an editor opened while
    // it ran read the tree mid-move.
    for (const e of editors.get(agentId) ?? []) e.reconcile();
  }
}

/** The checkout is gone: every editor over it drops what it holds. */
export function discardEditors(agentId: string): void {
  for (const e of [...(editors.get(agentId) ?? [])]) e.discard();
}
