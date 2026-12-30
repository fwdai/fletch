// A checkout file as the editor holds it: the buffer, what the editor knows
// of the file on disk, and the saves between the two.
//
// It is an object of its own, not state of the editor component, because its
// obligations outlive the editor. Closing an editor mid-save must not take
// the save out of a commit's way, and edits that could not be saved must
// still be there when the file is opened again. So a document lives from the
// first editor over a path until it has nothing left to answer for: no
// editor showing it, no unsaved edit, no save in flight. All that time it is
// registered with `store/openEditors`, which is how tree operations wait for
// it, stop for it, and tell it to look again.
//
// The file is not the editor's alone: the agent writes it, and a stash, a
// pull or a branch switch replaces it. The document holds to two rules:
//
//  - it never writes over content it has not seen. Every save reads the file
//    first, and a file that is no longer what the document last saw there is
//    not written. Only the user's explicit "Keep mine" overwrites;
//  - when the tree may have moved it reads the file again. A buffer with no
//    edits of its own takes the new content; one with edits keeps them and
//    stops saving (`conflict`) until the user picks a side.
//
// Saves and re-reads run one at a time, in order, so no decision is made on
// a read that a write has since overtaken.
import type { CheckoutFileContents, DiffBaseMode } from "@/api";
import type { Engine } from "@/api/engine";
import { useAppStore } from "@/store";
import { editorsReleased, type FlushOutcome, trackEditor } from "@/store/openEditors";

export type SaveState = "idle" | "saving" | "saved" | "error";

/** What an editor draws. Replaced whole on every change. */
export interface DocumentView {
  /** The contents markers and "the agent's version" come from: what was
   *  loaded, until the tree moves under a clean buffer. */
  file: CheckoutFileContents;
  value: string;
  saveState: SaveState;
  /** The file changed on disk under edits of the buffer's own. */
  conflict: boolean;
}

/** How long after the last keystroke the buffer is written. */
const AUTOSAVE_MS = 600;
/** How long the "Saved" tick shows. */
const SAVED_MS = 1300;

/** What a read says is on disk, as far as overwriting it is concerned. The
 *  text alone is not it: the host answers a binary or oversized file with
 *  empty text and a deleted one with its base text, each of which can equal
 *  what the document holds while the file is something else entirely. */
interface Seen {
  kind: "text" | "binary" | "too-large" | "deleted";
  text: string;
}

export function seenOf(c: CheckoutFileContents): Seen {
  const kind = c.too_large
    ? "too-large"
    : c.binary
      ? "binary"
      : c.status === "D"
        ? "deleted"
        : "text";
  return { kind, text: c.text };
}

/** Whether a read (`null`: the file could not be read) shows what was last
 *  seen. An unreadable file is never the same. */
const same = (known: Seen, read: CheckoutFileContents | null): boolean => {
  if (!read) return false;
  const now = seenOf(read);
  return now.kind === known.kind && now.text === known.text;
};

const OK: FlushOutcome = { ok: true };

const documents = new Map<string, CheckoutDocument>();
const keyOf = (agentId: string, path: string) => `${agentId}\n${path}`;

/** The document over `path`: the one already open (an editor remounting, or
 *  edits kept from before), else a new one over `loaded`. */
export function openDocument(
  api: Engine["api"],
  agentId: string,
  path: string,
  loaded: CheckoutFileContents,
): CheckoutDocument {
  const key = keyOf(agentId, path);
  let doc = documents.get(key);
  if (!doc) {
    doc = new CheckoutDocument(api, agentId, path, loaded);
    documents.set(key, doc);
  }
  return doc;
}

/** The document holding unsaved edits to `path`, if one does: what a loader
 *  must show in place of whatever it read from disk. */
export function draftOf(agentId: string, path: string): CheckoutDocument | undefined {
  const doc = documents.get(keyOf(agentId, path));
  return doc?.unsaved ? doc : undefined;
}

export class CheckoutDocument {
  private view: DocumentView;
  private disk: Seen;
  private readonly listeners = new Set<() => void>();
  private timer: ReturnType<typeof setTimeout> | null = null;
  private fade: ReturnType<typeof setTimeout> | null = null;
  private queue: Promise<unknown> = Promise.resolve();
  private rereadWaiting = false;
  private viewers = 0;
  private diffBase: DiffBaseMode | undefined;
  private reload: (() => void) | null = null;
  /** No editor has attached yet: what it was built from was just read. */
  private fresh = true;
  private retired = false;
  private readonly untrack: () => void;

  constructor(
    private readonly api: Engine["api"],
    readonly agentId: string,
    readonly path: string,
    loaded: CheckoutFileContents,
  ) {
    this.view = { file: loaded, value: loaded.text, saveState: "idle", conflict: false };
    this.disk = seenOf(loaded);
    this.untrack = trackEditor(agentId, {
      flush: () => this.flush(),
      reconcile: () => void this.reconcile(),
      discard: () => this.retire(),
    });
  }

  // ── what an editor reads ─────────────────────────────────────────────────

  subscribe = (listener: () => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  getView = () => this.view;

  /** The buffer holds edits that are not on disk. */
  get unsaved(): boolean {
    return !this.retired && (this.view.conflict || this.view.value !== this.disk.text);
  }

  private set(patch: Partial<DocumentView>) {
    this.view = { ...this.view, ...patch };
    for (const l of this.listeners) l();
  }

  // ── an editor coming and going ───────────────────────────────────────────

  /** An editor shows this document. `onReload` loads the file afresh, for
   *  when the document can no longer be edited in place. Returns the detach,
   *  which saves on the way out and keeps the document for as long as it has
   *  anything unsaved. */
  attach(diffBase: DiffBaseMode, onReload: () => void): () => void {
    this.viewers += 1;
    this.diffBase = diffBase;
    this.reload = onReload;
    if (this.fresh) {
      this.fresh = false;
    } else {
      // Kept from before: the file may have moved since, and edits a failed
      // save left behind get another try.
      void this.reconcile();
      if (this.unsaved && !this.view.conflict) this.scheduleSave();
    }
    return () => {
      this.viewers -= 1;
      if (this.reload === onReload) this.reload = null;
      void this.flush().then((outcome) => {
        if (this.viewers === 0) this.leftAlone(outcome);
      });
    };
  }

  /** The last editor closed and its parting save has settled. */
  private leftAlone(outcome: FlushOutcome) {
    if (this.retired) return;
    if (!this.unsaved) return this.retire();
    // The edits stay, here, for the file's next opening; nothing on screen
    // says so any more, so the app does.
    useAppStore
      .getState()
      .setLastError(
        !outcome.ok && outcome.why === "failed"
          ? `Your edits to ${this.path} could not be saved. They are kept: open the file to retry.`
          : `Your edits to ${this.path} are kept but not saved: the file changed on disk. Open it to choose which to keep.`,
      );
  }

  /** Nothing left to answer for: out of the registry and the map. */
  private retire() {
    if (this.retired) return;
    this.retired = true;
    this.cancelTimer();
    if (this.fade) clearTimeout(this.fade);
    this.untrack();
    const key = keyOf(this.agentId, this.path);
    if (documents.get(key) === this) documents.delete(key);
  }

  // ── disk ─────────────────────────────────────────────────────────────────

  private cancelTimer() {
    if (this.timer) clearTimeout(this.timer);
    this.timer = null;
  }

  /** One job at a time, in the order asked for. */
  private enqueue<T>(job: () => Promise<T>): Promise<T> {
    const run = this.queue.then(job);
    this.queue = run.catch(() => {});
    return run;
  }

  /** The file as it is on disk now, or null when it can't be read. */
  private read(): Promise<CheckoutFileContents | null> {
    return this.api.readCheckoutFile(this.agentId, this.path, this.diffBase).catch(() => null);
  }

  private write(text: string): Promise<void> {
    return this.api.writeCheckoutFile(this.agentId, this.path, text).then(() => {
      this.disk = { kind: "text", text };
    });
  }

  /** The file moved under edits of the buffer's own: keep them, stop saving. */
  private flagConflict(): FlushOutcome {
    this.cancelTimer();
    this.set({ conflict: true, saveState: "idle" });
    return { ok: false, path: this.path, why: "conflict" };
  }

  private saved(text: string) {
    // Only settle to "saved" if no newer keystroke landed mid-write.
    if (this.view.value !== text) return this.scheduleSave();
    this.set({ saveState: "saved" });
    if (this.fade) clearTimeout(this.fade);
    this.fade = setTimeout(() => {
      if (this.view.saveState === "saved") this.set({ saveState: "idle" });
    }, SAVED_MS);
  }

  private async save(): Promise<FlushOutcome> {
    if (this.retired) return OK;
    if (this.view.conflict) return { ok: false, path: this.path, why: "conflict" };
    if (!this.unsaved) return OK;
    this.set({ saveState: "saving" });
    await editorsReleased(this.agentId);
    const now = await this.read();
    if (this.retired) return OK;
    if (!same(this.disk, now)) return this.flagConflict();
    const text = this.view.value;
    try {
      await this.write(text);
      this.saved(text);
      return OK;
    } catch {
      this.set({ saveState: "error" });
      return { ok: false, path: this.path, why: "failed" };
    }
  }

  /** Save a beat after the last keystroke. */
  private scheduleSave() {
    this.set({ saveState: "saving" });
    this.cancelTimer();
    this.timer = setTimeout(() => void this.flush(), AUTOSAVE_MS);
  }

  /** Write the buffer now if it has unsaved edits, and say how that ended. */
  flush = (): Promise<FlushOutcome> => {
    this.cancelTimer();
    return this.enqueue(() => this.save());
  };

  /** Read the file again. One waiting re-read stands for every reason to
   *  look that arrives before it runs. */
  reconcile = (): Promise<unknown> => {
    if (this.rereadWaiting || this.retired) return this.queue;
    this.rereadWaiting = true;
    return this.enqueue(async () => {
      this.rereadWaiting = false;
      // In conflict the document already knows the file moved; alone and
      // clean it has nothing a read could change.
      if (this.retired || this.view.conflict || (this.viewers === 0 && !this.unsaved)) return;
      await editorsReleased(this.agentId);
      const now = await this.read();
      if (this.retired || same(this.disk, now)) return;
      if (this.unsaved) return void this.flagConflict();
      // Nothing of the buffer's own to lose. What can still be edited is
      // taken in place; anything else (unreadable, binary, too large) is the
      // loader's to show.
      if (!now || now.binary || now.too_large) {
        const reload = this.reload;
        this.retire();
        return reload?.();
      }
      this.disk = seenOf(now);
      this.set({ file: now, value: now.text, saveState: "idle" });
    });
  };

  // ── what the user does ───────────────────────────────────────────────────

  edit = (next: string) => {
    this.set({ value: next });
    // A conflicted buffer keeps what is typed; it is saved once a side is picked.
    if (!this.view.conflict) this.scheduleSave();
  };

  /** Resolve a conflict for the buffer: write it over what is on disk. The
   *  one unchecked write there is, because it is the one the user asked for
   *  knowing the file had changed. What is typed while it runs is kept, and
   *  saved the usual way. */
  keepMine = (): Promise<void> => {
    this.cancelTimer();
    return this.enqueue(async () => {
      if (this.retired) return;
      this.set({ saveState: "saving" });
      await editorsReleased(this.agentId);
      const text = this.view.value;
      try {
        await this.write(text);
        this.set({ conflict: false, saveState: "idle" });
        if (this.view.value !== text) this.scheduleSave();
      } catch {
        this.set({ saveState: "error" });
      }
    });
  };

  /** Replace the file and the buffer with `text` (Revert), under the same
   *  rule as any save: not over a file the document has not seen, and never
   *  while a conflict stands — that is "Reload" or "Keep mine" to settle.
   *  Typing since the request is the newer wish: the buffer then stays, and
   *  is saved. */
  replaceWith = (text: string): Promise<"done" | "conflict" | "failed"> => {
    const asked = this.view.value;
    this.cancelTimer();
    return this.enqueue(async () => {
      if (this.retired || this.view.conflict) return "conflict";
      this.set({ saveState: "saving" });
      await editorsReleased(this.agentId);
      if (!same(this.disk, await this.read())) {
        this.flagConflict();
        return "conflict";
      }
      try {
        await this.write(text);
      } catch {
        this.set({ saveState: "error" });
        return "failed";
      }
      if (this.view.value === asked) this.set({ value: text, saveState: "idle" });
      else this.scheduleSave();
      return "done";
    });
  };

  /** Resolve a conflict for the disk: drop the buffer, and the document with
   *  it. The caller loads the file again. */
  discard = () => this.retire();
}
