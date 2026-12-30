// The Files-panel editor: a transparent <textarea> over a live
// syntax-highlight layer, with line numbers and a git-style change gutter.
// Edits save themselves a beat after typing stops (⌘S saves now); Revert
// restores the agent's version. The buffer follows the file when the tree
// moves under it, and never overwrites a change it has not seen
// (`document.ts`). The "Diff" toggle
// swaps the editor for a read-only unified diff of the agent's changes, and an
// SVG's "Preview" toggle for the image it draws.
import { type KeyboardEvent, useMemo, useRef, useState } from "react";
import type { AgentRecord, CheckoutFileContents, DiffBaseMode } from "@/api";
import { Icon } from "@/components/Icon";
import { FileDiff } from "@/components/RightPanel/Code/DiffView";
import { useTreeSignal } from "@/components/RightPanel/Code/useAgentGit";
import { ImagePreview } from "@/components/RightPanel/ImagePreview";
import { CODE_THEMES } from "@/data/codeThemes";
import { langLabel } from "@/data/languages";
import { useAppStore } from "@/store";
import { bytesToBase64 } from "@/util/base64";
import { useHljsTheme } from "@/util/codeTheme";
import { highlightToHtml } from "@/util/highlight";
import { useDocument } from "./useDocument";
import { ViewerHeader } from "./ViewerHeader";

interface FileEditorProps {
  agent: AgentRecord;
  path: string;
  name: string;
  dir: string;
  /** The contents as loaded. The editor shows these until the tree moves
   *  under it. */
  file: CheckoutFileContents;
  diffBase: DiffBaseMode;
  onBack: () => void;
  /** Load the file afresh in a new editor. */
  onReload: () => void;
}

export function FileEditor({
  agent,
  path,
  name,
  dir,
  file: loaded,
  diffBase,
  onBack,
  onReload,
}: FileEditorProps) {
  const treeSignal = useTreeSignal(agent, path);
  const { file, value, saveState, conflict, edit, flush, keepMine, replaceWith, discardAndReload } =
    useDocument({ agentId: agent.id, path, loaded, diffBase, treeSignal, onReload });
  const originalText = file.text;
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

  const revert = async () => {
    // Restore the agent's version on disk and in the editor. A revert that
    // didn't happen leaves the buffer as it was: the file changed under it
    // (the conflict banner says so), or the write failed.
    const outcome = await replaceWith(originalText);
    if (outcome === "done") requestAnimationFrame(syncScroll);
    else if (outcome === "failed") setLastError(`Couldn't revert ${name}: the write failed.`);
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
      edit(next);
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

      {diffView ? (
        <FileDiff
          agentId={agent.id}
          path={path}
          lang={file.lang}
          isBuiltInTheme={isBuiltInTheme}
          base={diffBase}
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
          {conflict && (
            <div className="fp-banner flex-center conflict" role="alert">
              <Icon name="alert" size={12} />
              <span>This file changed on disk while you were editing it.</span>
              <span className="fp-banner-acts iflex-center">
                <button
                  className="fp-meta-btn iflex-center"
                  title="Drop your edits and show the file as it is on disk"
                  onClick={discardAndReload}
                >
                  Reload
                </button>
                <button
                  className="fp-meta-btn iflex-center"
                  title="Write your version over what is on disk"
                  onClick={() => void keepMine()}
                >
                  Keep mine
                </button>
              </span>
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
                value={value}
                wrap="off"
                spellCheck={false}
                autoCapitalize="off"
                autoCorrect="off"
                onChange={(e) => edit(e.target.value)}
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
            {conflict ? (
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
