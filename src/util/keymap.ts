// The app's keyboard map, as data. One place that both the global handler
// (`util/shortcuts.ts`) and Settings › Shortcuts read, so what the list says a
// key does and what the key does can't drift apart. Contextual bindings (the
// composer's Enter, the sidebar's arrows) are handled by their own components;
// they are listed here for the reader, not dispatched.

import { IS_MAC } from "@/util/platform";

/** A chord written as `Mod+Shift+K`: zero or more of `Mod` (⌘ on macOS, Ctrl
 *  elsewhere), `Shift` and `Alt`, then one key — a `KeyboardEvent.key` name
 *  (`ArrowUp`, `Escape`, `Enter`, `Backspace`, `Home`) or a single character. */
export type Combo = string;

export interface Shortcut {
  /** Stable id: the global handler's action table is keyed by it. */
  id: string;
  /** Alternatives, all doing the same thing (`↑` and `k`). */
  combos: Combo[];
  label: string;
  /** When the chord applies, or what it does beyond the label. */
  description?: string;
  /** Only offered on macOS (dictation depends on Apple's recognizer). */
  macOnly?: boolean;
  /** Global but not rebindable — Escape is a convention, not a preference. */
  fixed?: boolean;
}

export interface ShortcutGroup {
  label: string;
  /** Dispatched from the window-level handler, anywhere in the app. Groups
   *  without it are handled by the component they belong to. */
  global?: boolean;
  items: Shortcut[];
}

export const SHORTCUT_GROUPS: readonly ShortcutGroup[] = [
  {
    label: "Navigation",
    global: true,
    items: [
      {
        id: "palette",
        combos: ["Mod+K"],
        label: "Command palette",
        description:
          "Every action and every agent, project and run in one search. Type to find, ↵ to run.",
      },
      {
        id: "search",
        combos: ["Mod+Shift+F"],
        label: "Search the sidebar",
        description:
          "Focus the sidebar search, showing the sidebar if hidden; ↓ steps into the list.",
      },
      {
        id: "focusProject",
        combos: ["Mod+Shift+P"],
        label: "Focus on this project",
        description:
          "Narrow the sidebar to the current project, showing the sidebar if hidden; pressed again, show all projects.",
      },
      {
        id: "prevAgent",
        combos: ["Mod+Shift+["],
        label: "Previous in the sidebar",
        description:
          "Select the row above: agents, drafts and workflow runs, in the order shown. Shows the sidebar if hidden.",
      },
      {
        id: "nextAgent",
        combos: ["Mod+Shift+]"],
        label: "Next in the sidebar",
        description: "Select the row below, wrapping at the end.",
      },
      {
        id: "home",
        combos: ["Mod+Shift+H"],
        label: "Home",
        description: "Leave the current agent for Home.",
      },
      {
        id: "history",
        combos: ["Mod+Y"],
        label: "History",
        description: "Open or close the archived agents list.",
      },
      {
        id: "usage",
        combos: ["Mod+Shift+U"],
        label: "Usage report",
        description: "Open or close the token usage report.",
      },
      {
        id: "limits",
        combos: ["Mod+U"],
        label: "Usage",
        description:
          "How much of each account's plan is used and when it resets, in a popover; the usage report from there.",
      },
      {
        id: "quickSettings",
        combos: ["Mod+,"],
        label: "Quick settings",
        description: "Theme, panels and providers in a popover; All settings from there.",
      },
      {
        id: "roadmap",
        combos: ["Mod+Shift+R"],
        label: "Roadmap",
        description: "Open the current project's roadmap; pressed there, leave it.",
      },
      {
        id: "projectSettings",
        combos: ["Mod+Shift+,"],
        label: "Project settings",
        description: "Open the current project's settings; pressed there, leave them.",
      },
      {
        id: "shortcuts",
        combos: ["Mod+/"],
        label: "Keyboard shortcuts",
        description: "Open this list.",
      },
      {
        id: "escape",
        combos: ["Escape"],
        label: "Close",
        description: "Dismiss the open screen, popover or menu.",
        fixed: true,
      },
    ],
  },
  {
    label: "Agents",
    global: true,
    items: [
      {
        id: "newAgent",
        combos: ["Mod+N"],
        label: "New agent",
        description: "Start a draft in the project an agent was last started in.",
      },
      {
        id: "addProject",
        combos: ["Mod+O"],
        label: "Add project",
        description: "Open a folder, clone from GitHub, or create a new repository.",
      },
      {
        id: "focusComposer",
        combos: ["Mod+L"],
        label: "Focus the composer",
        description: "Put the caret in the message box of the open agent or draft.",
      },
      {
        id: "openInEditor",
        combos: ["Mod+Shift+O"],
        label: "Open in editor",
        description: "Open the agent's checkout in the editor last picked from the title bar.",
      },
      {
        id: "stopAgent",
        combos: ["Mod+."],
        label: "Stop the agent",
        description: "Interrupt the selected agent's turn.",
      },
      {
        id: "compactAgent",
        combos: ["Mod+Shift+K"],
        label: "Compact the conversation",
        description:
          "Summarize the selected agent's earlier turns to free context. Claude agents, while idle.",
      },
      {
        id: "archiveAgent",
        combos: ["Mod+Backspace"],
        label: "Archive the agent",
        description: "Archive the selected agent once it is idle. Restore it from History.",
      },
    ],
  },
  {
    label: "Panels",
    global: true,
    items: [
      // Left bracket, left rail; right bracket, right rail. Shift on the same
      // keys steps through agents, so the brackets are one small family.
      // ⌘B stays as an alternative: it was the binding before the brackets, and
      // it is what VS Code and Cursor hands reach for.
      { id: "toggleSidebar", combos: ["Mod+["], label: "Toggle the sidebar" },
      { id: "togglePanel", combos: ["Mod+]"], label: "Toggle the side panel" },
      {
        id: "panelCode",
        combos: ["Mod+1"],
        label: "Code panel",
        description: "Show the Code tab, opening the side panel if hidden.",
      },
      {
        id: "panelGit",
        combos: ["Mod+2"],
        label: "Git details",
        description: "Show the Code tab with branches, commits and the pull request unfolded.",
      },
      { id: "panelRun", combos: ["Mod+3"], label: "Preview panel" },
      { id: "panelTerminal", combos: ["Mod+4"], label: "Terminal panel" },
      { id: "toggleTheme", combos: ["Mod+Shift+L"], label: "Switch light / dark theme" },
    ],
  },
  {
    label: "Chat",
    items: [
      { id: "send", combos: ["Enter"], label: "Send the message" },
      { id: "newline", combos: ["Shift+Enter"], label: "New line" },
      { id: "find", combos: ["Mod+F"], label: "Find in the conversation" },
      {
        id: "prevTurn",
        combos: ["Alt+ArrowUp"],
        label: "Previous message",
        description: "Scroll to the user turn above, from anywhere but a text field.",
      },
      { id: "nextTurn", combos: ["Alt+ArrowDown"], label: "Next message" },
      {
        id: "dictation",
        combos: ["Mod+Shift+D"],
        label: "Dictate",
        description: "Start or stop dictation into the composer.",
        macOnly: true,
      },
      {
        id: "cancel",
        combos: ["Escape"],
        label: "Cancel",
        description: "Discard a dictation in progress, or stop the turn while it is stopping.",
      },
    ],
  },
  {
    label: "Sidebar list (with a row focused)",
    items: [
      { id: "rowStep", combos: ["ArrowUp", "ArrowDown"], label: "Move between rows" },
      { id: "rowEnds", combos: ["Home", "End"], label: "First / last row" },
      { id: "rowOpen", combos: ["Enter", "Space"], label: "Open the row" },
    ],
  },
  {
    label: "Side panel",
    items: [
      {
        id: "save",
        combos: ["Mod+S"],
        label: "Save the file",
        description: "Code tab. Edits autosave; this flushes the pending one.",
      },
      {
        id: "commit",
        combos: ["Mod+Enter"],
        label: "Commit",
        description: "Code tab, from the commit message. Also submits review and feedback forms.",
      },
      { id: "findTerminal", combos: ["Mod+F"], label: "Search the terminal" },
    ],
  },
];

/** The shortcuts the window-level handler dispatches, by id. */
export const GLOBAL_SHORTCUTS: readonly Shortcut[] = SHORTCUT_GROUPS.filter(
  (g) => g.global,
).flatMap((g) => g.items);

export const SHORTCUT_BY_ID: Readonly<Record<string, Shortcut>> = Object.fromEntries(
  SHORTCUT_GROUPS.flatMap((g) => g.items).map((it) => [it.id, it]),
);

// ---- User overrides ----------------------------------------------------------

/** The user's rebindings: shortcut id → the chords that replace its defaults.
 *  Only global shortcuts are rebindable; contextual ones are handled by their
 *  components and read this map not at all. */
export type ShortcutOverrides = Record<string, Combo[]>;

/** The chords `shortcut` answers to right now: the override when there is one,
 *  else its defaults. */
export function effectiveCombos(shortcut: Shortcut, overrides: ShortcutOverrides): Combo[] {
  return overrides[shortcut.id] ?? shortcut.combos;
}

/** Chords the native macOS menu owns; the app never sees them, so binding one
 *  would look like a shortcut that does nothing (or closes the window). */
const RESERVED_COMBOS: ReadonlySet<Combo> = new Set([
  "Mod+W",
  "Mod+Q",
  "Mod+M",
  "Mod+H",
  "Mod+Alt+H",
  "Mod+Z",
  "Mod+Shift+Z",
  "Mod+X",
  "Mod+C",
  "Mod+V",
  "Mod+A",
]);

/** Ids the user may rebind: global, and not one of the fixed conventions. */
export const REBINDABLE_IDS: ReadonlySet<string> = new Set(
  GLOBAL_SHORTCUTS.filter((it) => !it.fixed).map((it) => it.id),
);

/** Why `combo` can't be bound to shortcut `id`, or null when it can. A global
 *  chord needs a modifier so it never fights a text field for a plain key, and
 *  it can't be one a contextual surface already answers to — those listeners
 *  are fixed, so the chord would fire both. */
export function bindingProblem(
  id: string,
  combo: Combo,
  overrides: ShortcutOverrides,
): string | null {
  if (!parseCombo(combo).mod) return "Global shortcuts need ⌘ or Ctrl";
  if (RESERVED_COMBOS.has(combo)) return "Taken by the system menu";
  for (const group of SHORTCUT_GROUPS) {
    for (const other of group.items) {
      if (other.id === id) continue;
      const combos = group.global ? effectiveCombos(other, overrides) : other.combos;
      if (combos.includes(combo)) {
        return group.global
          ? `Already bound to “${other.label}”`
          : `Used by “${other.label}” (${group.label})`;
      }
    }
  }
  return null;
}

/** Why shortcut `id` can't go back to its defaults right now, or null when it
 *  can: another shortcut may have been rebound onto one of them since. Putting
 *  the defaults back regardless would leave two actions on one chord, with
 *  only the first in dispatch order reachable. */
export function resetProblem(id: string, overrides: ShortcutOverrides): string | null {
  const shortcut = SHORTCUT_BY_ID[id];
  if (!shortcut || !(id in overrides)) return null;
  for (const combo of shortcut.combos) {
    const why = bindingProblem(id, combo, overrides);
    if (why) return why;
  }
  return null;
}

/** The groups worth showing on this platform. */
export function visibleShortcutGroups(mac = IS_MAC): ShortcutGroup[] {
  return SHORTCUT_GROUPS.map((g) => ({
    ...g,
    items: g.items.filter((it) => mac || !it.macOnly),
  }));
}

interface ParsedCombo {
  mod: boolean;
  shift: boolean;
  alt: boolean;
  key: string;
}

export function parseCombo(combo: Combo): ParsedCombo {
  const parts = combo.split("+");
  const key = parts.pop() ?? "";
  const mods = new Set(parts);
  return { mod: mods.has("Mod"), shift: mods.has("Shift"), alt: mods.has("Alt"), key };
}

/** The punctuation the map may name, with the physical key each sits on in the
 *  US layout — the stand-in when a modifier has left `key` with no name. */
const PUNCTUATION_CODES: Record<string, string> = {
  "[": "BracketLeft",
  "]": "BracketRight",
  ",": "Comma",
  ".": "Period",
  "/": "Slash",
  "\\": "Backslash",
  "`": "Backquote",
  "-": "Minus",
  "=": "Equal",
  ";": "Semicolon",
  "'": "Quote",
};

/** The platform's command modifier: ⌘ on macOS, Ctrl elsewhere. The other one
 *  is not a stand-in — a ⌃ chord on a Mac is its own thing (Emacs bindings in
 *  a text field), and the Windows key is never a shortcut modifier. */
export function isModDown(e: KeyboardEvent, mac = IS_MAC): boolean {
  return mac ? e.metaKey : e.ctrlKey;
}

/** Whether `e` is `combo`. The key is whatever [`keyOf`] says the event is,
 *  the same answer the recorder writes, so a keypress answers to exactly one
 *  chord. */
export function matchesCombo(e: KeyboardEvent, combo: Combo, mac = IS_MAC): boolean {
  const c = parseCombo(combo);
  if (c.mod !== isModDown(e, mac)) return false;
  if (c.shift !== e.shiftKey) return false;
  if (c.alt !== e.altKey) return false;
  const key = keyOf(e);
  if (key === null) return false;
  return key.length === 1 ? key === c.key.toUpperCase() : key === c.key;
}

/** Whether `combo` is well-formed: known modifiers, no repeats, and a key the
 *  map can match and format. Guards what comes back from storage; the recorder
 *  only ever produces well-formed chords. */
export function isValidCombo(combo: Combo): boolean {
  const parts = combo.split("+");
  const key = parts.pop() ?? "";
  if (parts.length !== new Set(parts).size) return false;
  if (!parts.every((p) => p === "Mod" || p === "Shift" || p === "Alt")) return false;
  return (
    /^[A-Za-z0-9]$/.test(key) ||
    key in PUNCTUATION_CODES ||
    key === "Space" ||
    NAMED_KEYS.has(key) ||
    /^F([1-9]|1[0-2])$/.test(key)
  );
}

const CODE_TO_PUNCTUATION: Record<string, string> = Object.fromEntries(
  Object.entries(PUNCTUATION_CODES).map(([key, code]) => [code, key]),
);

const NAMED_KEYS: ReadonlySet<string> = new Set([
  "ArrowUp",
  "ArrowDown",
  "ArrowLeft",
  "ArrowRight",
  "Enter",
  "Backspace",
  "Delete",
  "Escape",
  "Home",
  "End",
  "PageUp",
  "PageDown",
  "Tab",
]);

/** What Shift makes of each unshifted key on a US layout, inverted, so a
 *  shifted press still names the key the layout has there. */
const UNSHIFTED: Record<string, string> = {
  "!": "1",
  "@": "2",
  "#": "3",
  $: "4",
  "%": "5",
  "^": "6",
  "&": "7",
  "*": "8",
  "(": "9",
  ")": "0",
  "{": "[",
  "}": "]",
  "<": ",",
  ">": ".",
  "?": "/",
  "|": "\\",
  "~": "`",
  _: "-",
  "+": "=",
  ":": ";",
  '"': "'",
};

/** The one key name `e` stands for, as the map writes it, or null for a lone
 *  modifier or a key the map has no name for. Shared by the recorder and the
 *  matcher, so what one writes the other fires on and nothing else — the
 *  layout's own key first (a Dvorak ⌘S is S, its ⌘, is a comma wherever the
 *  key sits, ⌘⇧1 is 1), and only when a modifier has turned the key into
 *  something with no name (Option on macOS: ⌥N is `˜`) does the physical key
 *  stand in. One answer per keypress, so nothing can match two chords. */
export function keyOf(e: KeyboardEvent): string | null {
  // Unshifting undoes Shift, so it only applies while Shift is held: a layout
  // that has `!` on a key of its own must not read as the digit under US-`!`.
  const typed = (e.shiftKey && UNSHIFTED[e.key]) || e.key;
  if (/^[a-z0-9]$/i.test(typed)) return typed.toUpperCase();
  if (typed in PUNCTUATION_CODES) return typed;
  if (typed === " ") return "Space";
  if (NAMED_KEYS.has(typed) || /^F([1-9]|1[0-2])$/.test(typed)) return typed;
  const punctuation = CODE_TO_PUNCTUATION[e.code];
  if (punctuation) return punctuation;
  if (/^Key[A-Z]$/.test(e.code)) return e.code.slice(3);
  if (/^Digit[0-9]$/.test(e.code)) return e.code.slice(5);
  return null;
}

/** The chord `e` is, written the way the map writes them — the recorder's
 *  half of `matchesCombo`. Null when [`keyOf`] has no name for the key, so
 *  the recorder keeps waiting. */
export function comboFromEvent(e: KeyboardEvent, mac = IS_MAC): Combo | null {
  const key = keyOf(e);
  if (key === null) return null;
  const mods = [isModDown(e, mac) && "Mod", e.altKey && "Alt", e.shiftKey && "Shift"];
  return [...mods.filter(Boolean), key].join("+");
}

const MAC_KEYS: Record<string, string> = {
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  Enter: "↵",
  Backspace: "⌫",
  Escape: "Esc",
};

const OTHER_KEYS: Record<string, string> = {
  ArrowUp: "↑",
  ArrowDown: "↓",
  ArrowLeft: "←",
  ArrowRight: "→",
  Escape: "Esc",
};

/** A chord as the platform writes it: `⌘⇧L` on macOS, `Ctrl+Shift+L` elsewhere.
 *  Modifier order follows the app's existing hints (⌘ first), not Apple's menus. */
export function formatCombo(combo: Combo, mac = IS_MAC): string {
  const c = parseCombo(combo);
  const key = c.key.length === 1 ? c.key.toUpperCase() : c.key;
  if (mac) {
    const mods = `${c.mod ? "⌘" : ""}${c.alt ? "⌥" : ""}${c.shift ? "⇧" : ""}`;
    return mods + (MAC_KEYS[key] ?? key);
  }
  const parts = [c.mod && "Ctrl", c.alt && "Alt", c.shift && "Shift", OTHER_KEYS[key] ?? key];
  return parts.filter(Boolean).join("+");
}
