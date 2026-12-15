// The Code panel's two remembered choices, in one place so nothing else spells
// the keys: which mode it opens in, and what diffs measure against (the scope
// switch). Both are per machine, not per agent.
import type { DiffBaseMode } from "@/api";

export type CodeMode = "changes" | "explore";

const MODE_KEY = "q2:codeMode";
const BASE_KEY = "q2:diffBase";

/** Anything but "explore" opens Changes — including the retired "files" and
 *  "live" values earlier builds stored. */
export function parseMode(raw: string | null): CodeMode {
  return raw === "explore" ? "explore" : "changes";
}

export function parseBase(raw: string | null): DiffBaseMode {
  return raw === "head" ? "head" : "fork";
}

export const loadMode = (): CodeMode => parseMode(localStorage.getItem(MODE_KEY));
export const saveMode = (mode: CodeMode) => localStorage.setItem(MODE_KEY, mode);

export const loadBase = (): DiffBaseMode => parseBase(localStorage.getItem(BASE_KEY));
export const saveBase = (base: DiffBaseMode) => localStorage.setItem(BASE_KEY, base);

/** Announced on `window` when the choices are set from outside the panel, so
 *  a panel that is already mounted takes them up (`onPreset`). */
const PRESET_EVENT = "q2:codePreset";

/** Show every change since the fork in the Code panel: saved for a panel
 *  that mounts later, and announced to one that is on screen now. */
export function presetReviewAllChanges() {
  saveMode("changes");
  saveBase("fork");
  window.dispatchEvent(new Event(PRESET_EVENT));
}

/** Run `apply` whenever the choices are preset from outside the panel.
 *  Returns the unsubscribe. */
export function onPreset(apply: () => void): () => void {
  window.addEventListener(PRESET_EVENT, apply);
  return () => window.removeEventListener(PRESET_EVENT, apply);
}
