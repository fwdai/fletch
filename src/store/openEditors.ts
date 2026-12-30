// The editors holding a buffer over a file of an agent's checkout, and the
// one rule between them and anything that reads or moves that working tree
// (a commit, a stash, a pull, a branch switch, a handoff to the agent):
//
//   the tree operation first has every unsaved edit on disk, no editor writes
//   while it runs, and every editor looks at its file again once it is done.
//
// An editor's buffer is a private copy of a file. Left out of this, a commit
// misses the edit still waiting on its autosave, and a stash is undone by the
// next save of a buffer that predates it. The editor keeps its own half
// (`useDiskSync`): it never writes over disk content it has not seen.
//
// Module state rather than store state: these are callbacks into mounted
// components, nothing a selector reads, and a tree operation must reach them
// from outside React.

export interface OpenEditor {
  /** Write the buffer if it has unsaved edits; settles once it is on disk, or
   *  once the editor has given up on writing it. Never rejects. */
  flush: () => Promise<void>;
  /** The tree may have moved: read the file again. */
  reconcile: () => void;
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
 *  above. Whatever `fn` does — resolve, reject — the editors are released and
 *  told to look again. */
export async function withEditorsSettled<T>(agentId: string, fn: () => Promise<T>): Promise<T> {
  await Promise.all([...(editors.get(agentId) ?? [])].map((e) => e.flush()));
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
