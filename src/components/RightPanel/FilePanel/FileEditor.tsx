// The Files-panel editor: a transparent <textarea> over a live
// syntax-highlight layer, with line numbers and a git-style change gutter.
// Edit, ⌘S to save, Revert to restore the agent's version. A save never
// overwrites a change the editor has not seen: the agent and git write these
// files too, so every save names the text it expects to replace, and one that
// finds something else stops for the user to choose. The "Diff" toggle
// swaps the editor for a read-only unified diff of the agent's changes, and an
// SVG's "Preview" toggle for the image it draws.
import { type KeyboardEvent, useEffect, useMemo, useRef, useState } from "react";
import type { AgentRecord, CheckoutFileContents, DiffBaseMode, ExpectedOnDisk } from "@/api";
import { useEngine } from "@/api/engine";
import { Icon } from "@/components/Icon";
import { FileDiff } from "@/components/RightPanel/Code/DiffView";
import { ImagePreview } from "@/components/RightPanel/ImagePreview";
import { CODE_THEMES } from "@/data/codeThemes";
import { langLabel } from "@/data/languages";
import { useAppStore } from "@/store";
import { editorDraftKey } from "@/store/editorDrafts";
import { gitScopeKey } from "@/store/git";
import { bytesToBase64 } from "@/util/base64";
import { useHljsTheme } from "@/util/codeTheme";
import { highlightToHtml } from "@/util/highlight";
import { ConflictBanner } from "./ConflictBanner";
import { ViewerHeader } from "./ViewerHeader";

interface FileEditorProps {
  agent: AgentRecord;
  path: string;
  name: string;
  dir: string;
  file: CheckoutFileContents;
  diffBase: DiffBaseMode;
  onBack: () => void;
  /** Load the file afresh, in a new editor. */
  onReload: () => void;
}

/** Shown when the editor closes on edits it could not save without undoing a
 *  change: nobody is left on screen to choose, so the edits are kept for the
 *  file's next opening (`GitSlice.editorDrafts`). */
const notSaved = (path: string) =>
  `Your edits to ${path} were not saved because the file changed on disk. They are kept until you quit: open the file to choose which version stays.`;

export function FileEditor({
  agent,
  path,
  name,
  dir,
  file,
  diffBase,
  onBack,
  onReload,
}: FileEditorProps) {
  const { api, hostId } = useEngine();
  const originalText = file.text;
  // Whether the file is on disk. One that is not is still shown — a deleted
  // file as the text it held — so the text on screen is not then what disk
  // holds, and nothing may conclude from the two matching that it is.
  const onDiskAtLoad = !(file.missing ?? file.status === "D");
  // Edits an earlier editor over this file could not save (the file had
  // changed under them) and left for this one. They are the buffer, and the
  // conflict stands until the user picks a side. Kept edits that are exactly
  // what the file now holds on disk have nothing left to settle.
  const draftKey = editorDraftKey(hostId, agent.id, path);
  const [kept] = useState(() => {
    const draft = useAppStore.getState().editorDrafts[draftKey];
    const settled = onDiskAtLoad && draft === originalText;
    return draft !== undefined && !settled ? draft : undefined;
  });
  const [value, setValue] = useState(kept ?? originalText);
  // Files auto-save a short beat after you stop typing — no Save button. This
  // drives the quiet status line; `savedRef` tracks what's currently on disk.
  const [saveState, setSaveState] = useState<"idle" | "saving" | "saved" | "error">("idle");
  // "code" = editable view; "diff" = read-only unified diff of agent changes;
  // "preview" = the file drawn as the image it is (an SVG).
  const [view, setView] = useState<"code" | "diff" | "preview">("code");
  // Only changed files have a diff worth showing.
  const canDiff = !!file.status;
  const diffView = view === "diff" && canDiff;
  const imageMime = file.image?.mime;
  // Drawn from the buffer, not from what was read, so it follows the edits.
  const preview = useMemo(
    () =>
      view === "preview" && imageMime
        ? { mime: imageMime, data: bytesToBase64(new TextEncoder().encode(value)) }
        : null,
    [view, imageMime, value],
  );

  // Syntax theme: "quorum" uses our palette (gated by the `cq` class); other
  // families load a highlight.js stylesheet that follows the app's dark/light.
  const isBuiltInTheme = useHljsTheme();
  const codeTheme = useAppStore((s) => s.codeTheme);
  const setCodeTheme = useAppStore((s) => s.setCodeTheme);
  const setLastError = useAppStore((s) => s.setLastError);

  const taRef = useRef<HTMLTextAreaElement>(null);
  const hlRef = useRef<HTMLPreElement>(null);
  const gutRef = useRef<HTMLDivElement>(null);
  // Autosave bookkeeping: last text written to disk, the latest buffer (for
  // the writes, which outlive a render and the editor itself), and the pending
  // debounce timer.
  const savedRef = useRef(originalText);
  const valueRef = useRef(value);
  const timerRef = useRef<ReturnType<typeof setTimeout> | null>(null);
  // The buffer changes in one place, state and ref together. A write still
  // queued when the editor closes reads the ref, and an effect that synced it
  // after a render would never run for a change made by then.
  const setBuffer = (next: string) => {
    valueRef.current = next;
    setValue(next);
  };
  // Moves with every write that lands, for views drawn from the file on disk.
  const [writes, setWrites] = useState(0);

  const lines = value.split("\n");
  const origLines = useMemo(() => originalText.split("\n"), [originalText]);
  const editedFromAgent = value !== originalText;
  const isDeleted = file.status === "D";

  const addSet = useMemo(() => new Set(file.chg_add), [file.chg_add]);
  const modSet = useMemo(() => new Set(file.chg_mod), [file.chg_mod]);

  const html = useMemo(() => {
    const out = highlightToHtml(value, file.lang);
    // A trailing newline renders an empty final line in the <textarea> but NOT
    // in a <pre>, leaving the highlight layer one line shorter — so it
    // under-scrolls at the bottom and the caret drifts above the code toward
    // EOF. Mirror that empty line so both layers are exactly the same height.
    return value.endsWith("\n") ? `${out}\n` : out;
  }, [value, file.lang]);

  // change gutter: at the agent's version → show its markers; once you diverge
  // → mark the lines you changed (vs the agent's version).
  const lineKind = (i: number): "add" | "mod" | "rem" | null => {
    if (!editedFromAgent) {
      if (file.status === "A") return "add";
      if (isDeleted) return "rem";
      if (addSet.has(i + 1)) return "add";
      if (modSet.has(i + 1)) return "mod";
      return null;
    }
    if (i >= origLines.length) return "add";
    if (lines[i] !== origLines[i]) return "mod";
    return null;
  };

  const syncScroll = () => {
    const ta = taRef.current;
    if (!ta) return;
    if (hlRef.current) {
      hlRef.current.scrollTop = ta.scrollTop;
      hlRef.current.scrollLeft = ta.scrollLeft;
    }
    if (gutRef.current) gutRef.current.scrollTop = ta.scrollTop;
  };

  // The file changed on disk under edits of this buffer's own. Saving stops
  // until the user picks a side.
  const [conflict, setConflict] = useState(kept !== undefined);
  // A Revert or a "Keep mine" is being carried out: the buffer is about to be
  // replaced, or written over the file as it stands. The editor takes no input
  // until that settles, so there is never typing to reconcile with it.
  const [held, setHeld] = useState(false);
  const heldRef = useRef(false);
  const hold = (on: boolean) => {
    heldRef.current = on;
    setHeld(on);
  };
  const conflictRef = useRef(kept !== undefined);
  // The buffer was given up for what is on disk: nothing of it is saved.
  const discardedRef = useRef(false);
  // The file as the editor last saw it on disk: what was loaded (absent, for a
  // file shown from its deleted contents), then whatever it last wrote. Every
  // guarded write names this as what it expects to replace.
  const diskRef = useRef<ExpectedOnDisk>(
    onDiskAtLoad ? { kind: "text", text: originalText } : { kind: "missing" },
  );
  /** Whether disk, as last seen, already holds exactly `text`. Not the same
   *  question as "is the buffer unedited" (`savedRef`): an unedited buffer
   *  over a deleted file shows text that disk does not hold. */
  const isOnDisk = (text: string) =>
    diskRef.current.kind === "text" && diskRef.current.text === text;

  const cancelTimer = () => {
    if (timerRef.current) clearTimeout(timerRef.current);
    timerRef.current = null;
  };

  // One write at a time, in the order asked for. Each names what it expects to
  // replace, and that is only known once the write before it has settled: two
  // in flight together would both expect the same text, and the second would
  // take the first for someone else's change.
  //
  // A queued write is counted in the store from the moment it is asked for
  // until it settles, so git actions on this workspace wait for all of it
  // (`GitSlice.editorSaves`), the wait in the queue included.
  const saves = gitScopeKey(hostId, agent.id);
  const queueRef = useRef<Promise<unknown>>(Promise.resolve());
  const queuedRef = useRef(0);
  const enqueue = (job: () => Promise<void>): Promise<void> => {
    queuedRef.current += 1;
    const run = queueRef.current.then(job).finally(() => {
      queuedRef.current -= 1;
    });
    queueRef.current = run.catch(() => {});
    useAppStore.getState().trackEditorSave(saves, run);
    return run;
  };
  /** `text` over the file if it is still as last seen; false when it is not. */
  const writeGuarded = async (text: string): Promise<boolean> => {
    const outcome = await api.writeCheckoutFile(agent.id, path, text, diskRef.current);
    if (outcome === "changed") return false;
    wrote(text);
    return true;
  };
  const wrote = (text: string) => {
    savedRef.current = text;
    diskRef.current = { kind: "text", text };
    // The buffer is on disk: nothing is left over for a later editor.
    useAppStore.getState().dropEditorDraft(draftKey);
    setWrites((n) => n + 1);
  };

  const flagConflict = () => {
    cancelTimer();
    conflictRef.current = true;
    setConflict(true);
    setSaveState("idle");
  };

  // Write the latest buffer to disk if it differs from what's there.
  const flush = () => {
    cancelTimer();
    return enqueue(async () => {
      const text = valueRef.current;
      if (text === savedRef.current || conflictRef.current) return;
      setSaveState("saving");
      try {
        if (!(await writeGuarded(text))) return flagConflict();
        // Only settle to "saved" if no newer keystroke landed mid-write.
        setSaveState(valueRef.current === text ? "saved" : "saving");
      } catch {
        setSaveState("error");
      }
    });
  };

  // Debounce a save after typing stops.
  const scheduleSave = () => {
    setSaveState("saving");
    cancelTimer();
    timerRef.current = setTimeout(() => {
      void flush();
    }, 600);
  };

  // Kept edits this editor did not take up (they match the file) are done with.
  useEffect(() => {
    if (kept === undefined) useAppStore.getState().dropEditorDraft(draftKey);
  }, [kept, draftKey]);

  // Let the "Saved" tick fade back to idle.
  useEffect(() => {
    if (saveState !== "saved") return;
    const t = setTimeout(() => setSaveState("idle"), 1300);
    return () => clearTimeout(t);
  }, [saveState]);

  // Flush any pending edit when the editor closes or switches files, so a save
  // mid-debounce is never lost. It takes its turn behind whatever is still
  // being written, and decides then: by that time a "Keep mine" in flight has
  // settled the conflict, and a save in flight has moved what to expect.
  // biome-ignore lint/correctness/useExhaustiveDependencies: the closing save is the path's and agent's
  useEffect(() => {
    return () => {
      cancelTimer();
      if (discardedRef.current) return;
      // Nothing in flight, no conflict standing and nothing unsaved: done.
      const unedited = valueRef.current === savedRef.current;
      if (queuedRef.current === 0 && !conflictRef.current && unedited) return;
      // The component is unmounting, so local state is gone — surface a final
      // save that failed, or could not be made without undoing a change,
      // through the global banner instead of losing it silently. `getState()`
      // avoids a stale closure in cleanup.
      const say = useAppStore.getState().setLastError;
      // Nobody is left to choose between the buffer and the file: keep the
      // buffer for the editor that next opens it, and say so the first time.
      const keep = (text: string) => {
        const store = useAppStore.getState();
        const known = store.editorDrafts[draftKey] !== undefined;
        store.keepEditorDraft(draftKey, text);
        if (!known) say(notSaved(path));
      };
      void enqueue(async () => {
        const text = valueRef.current;
        // A conflict still standing: what is kept is the buffer as it is now,
        // replacing whatever was kept before — or nothing at all, when the
        // buffer has come to be exactly what disk holds.
        if (conflictRef.current) {
          if (isOnDisk(text)) useAppStore.getState().dropEditorDraft(draftKey);
          else keep(text);
          return;
        }
        if (text === savedRef.current) return;
        try {
          if (!(await writeGuarded(text))) keep(text);
        } catch (e) {
          say(`Couldn't save ${path}: ${String(e)}`);
        }
      });
    };
  }, [agent.id, path, api, saves, draftKey]);

  // Restore the agent's version on disk and in the editor.
  const revert = () => {
    cancelTimer();
    hold(true);
    return enqueue(async () => {
      setSaveState("saving");
      try {
        // Not over a change this editor has not seen: that is the conflict's
        // to settle, and the buffer stays as it is.
        if (!(await writeGuarded(originalText))) return flagConflict();
        setBuffer(originalText);
        setSaveState("idle");
        requestAnimationFrame(syncScroll);
      } catch (e) {
        // Don't update the buffer/savedRef — disk still holds the edits, so the
        // editor must keep showing them rather than claim a revert that failed.
        setSaveState("error");
        setLastError(`Couldn't revert ${name}: ${String(e)}`);
      } finally {
        hold(false);
      }
    });
  };

  // Settle a conflict for the buffer: write it over what is on disk, the one
  // unguarded write, because the user asked for it knowing the file changed.
  const keepMine = () => {
    cancelTimer();
    hold(true);
    return enqueue(async () => {
      setSaveState("saving");
      try {
        const text = valueRef.current;
        await api.writeCheckoutFile(agent.id, path, text);
        wrote(text);
        conflictRef.current = false;
        setConflict(false);
        setSaveState("idle");
      } catch {
        setSaveState("error");
      } finally {
        hold(false);
      }
    });
  };

  // Settle a conflict for the disk: give the buffer up and load the file again.
  const reload = () => {
    cancelTimer();
    discardedRef.current = true;
    useAppStore.getState().dropEditorDraft(draftKey);
    onReload();
  };

  const onChange = (next: string) => {
    if (heldRef.current) return;
    setBuffer(next);
    // A conflicted buffer keeps what is typed; it is saved once a side is picked.
    if (!conflictRef.current) scheduleSave();
  };

  const onKeyDown = (e: KeyboardEvent<HTMLTextAreaElement>) => {
    const mod = e.metaKey || e.ctrlKey;
    if (mod && e.key.toLowerCase() === "s") {
      e.preventDefault();
      void flush(); // ⌘S just flushes the pending autosave immediately
      return;
    }
    if (e.key === "Tab") {
      e.preventDefault();
      const ta = e.currentTarget;
      const s = ta.selectionStart;
      const en = ta.selectionEnd;
      const next = `${value.slice(0, s)}  ${value.slice(en)}`;
      onChange(next);
      requestAnimationFrame(() => {
        ta.selectionStart = ta.selectionEnd = s + 2;
      });
    }
  };

  return (
    <div className="fp-wrap">
      <ViewerHeader
        name={name}
        dir={dir}
        onBack={onBack}
        status={file.status}
        dirty={saveState === "saving"}
        actions={
          canDiff || imageMime ? (
            <span className="fp-vh-actions iflex-center">
              {imageMime && (
                <button
                  className={`fp-meta-btn iflex-center ${preview ? "active" : ""}`}
                  title={preview ? "Back to the source" : "Show the image"}
                  onClick={() => setView((v) => (v === "preview" ? "code" : "preview"))}
                >
                  <Icon name="image" size={11} /> Preview
                </button>
              )}
              {canDiff && (
                <button
                  className={`fp-meta-btn iflex-center ${diffView ? "active" : ""}`}
                  title={diffView ? "Back to the file" : "Show what the agent changed"}
                  onClick={() => setView((v) => (v === "diff" ? "code" : "diff"))}
                >
                  <Icon name="diff" size={11} /> Diff
                </button>
              )}
            </span>
          ) : undefined
        }
      />

      {/* Above the views, not inside one: saving has stopped whichever is showing. */}
      {conflict && <ConflictBanner busy={held} onReload={reload} onKeepMine={keepMine} />}

      {diffView ? (
        <FileDiff
          agentId={agent.id}
          path={path}
          lang={file.lang}
          isBuiltInTheme={isBuiltInTheme}
          base={diffBase}
          rev={String(writes)}
        />
      ) : preview ? (
        <ImagePreview image={preview} name={name} />
      ) : (
        <>
          {isDeleted && (
            <div className="fp-banner flex-center del">
              <Icon name="trash" size={12} />
              <span>Deleted by the agent. Edits here re-create the file.</span>
            </div>
          )}
          {file.status === "A" && value === originalText && (
            <div className="fp-banner flex-center add">
              <Icon name="plus" size={12} />
              <span>New file added by the agent.</span>
            </div>
          )}

          <div className="fp-editor">
            <div className="fp-gutter" ref={gutRef}>
              <div className="fp-gutter-inner">
                {lines.map((_, i) => {
                  const k = lineKind(i);
                  return (
                    <div className="fp-gline" key={i}>
                      <span className="fp-num text-xs">{i + 1}</span>
                      <span className={`fp-bar ${k || ""}`}></span>
                    </div>
                  );
                })}
              </div>
            </div>
            <div className="fp-edit-main">
              <pre className={`fp-hl ${isBuiltInTheme ? "cq" : ""}`} ref={hlRef} aria-hidden="true">
                <code dangerouslySetInnerHTML={{ __html: html }} />
              </pre>
              <textarea
                ref={taRef}
                className="fp-ta"
                readOnly={held}
                value={value}
                wrap="off"
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                onChange={(e) => onChange(e.target.value)}
                onScroll={syncScroll}
                onKeyDown={onKeyDown}
              />
            </div>
          </div>
        </>
      )}

      <div className="fp-meta flex-center text-xs">
        <span className="fp-meta-lang">{langLabel(file.lang)}</span>
        {diffView ? (
          <>
            <span className="fp-meta-dot">·</span>
            <span>Diff vs {file.status === "A" ? "new file" : "base"}</span>
          </>
        ) : (
          <>
            <span className="fp-meta-dot">·</span>
            <span>{lines.length} lines</span>
            {conflict && !held ? (
              <>
                <span className="fp-meta-dot">·</span>
                <span className="fp-meta-failed">Not saved</span>
              </>
            ) : saveState === "saving" ? (
              <>
                <span className="fp-meta-dot">·</span>
                <span className="fp-meta-edited">Saving…</span>
              </>
            ) : saveState === "saved" ? (
              <>
                <span className="fp-meta-dot">·</span>
                <span className="fp-meta-saved">Saved ✓</span>
              </>
            ) : saveState === "error" ? (
              <>
                <span className="fp-meta-dot">·</span>
                <span className="fp-meta-failed">Save failed</span>
              </>
            ) : editedFromAgent ? (
              <>
                <span className="fp-meta-dot">·</span>
                <span className="fp-meta-edited">Edited</span>
              </>
            ) : null}
          </>
        )}
        <span className="fp-meta-grow"></span>
        {!diffView && editedFromAgent && !conflict && (
          <button
            className="fp-meta-btn iflex-center"
            title="Discard edits, restore the agent's version"
            disabled={held}
            onClick={() => void revert()}
          >
            <Icon name="refresh" size={11} /> Revert
          </button>
        )}
        <select
          className="fp-theme-select text-xs"
          value={codeTheme}
          onChange={(e) => setCodeTheme(e.target.value)}
          title="Syntax highlighting theme"
        >
          {CODE_THEMES.map((t) => (
            <option key={t.id} value={t.id}>
              {t.label}
            </option>
          ))}
        </select>
      </div>
    </div>
  );
}
