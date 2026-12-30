import { useEffect } from "react";
import { activeEngine } from "@/api/engine";
import { stepSelection } from "@/components/Sidebar/rowNav";
import { openInPreferredEditor } from "@/components/TitleBar/OpenInEditor/editors";
import { escapeTaken } from "@/components/ui/useEscape";
import type { FeatureFlags } from "@/storage/preferences";
import type { AppState } from "@/store";
import { hostStore, onHost, useAppStore } from "@/store";
import { activeGateReason, type GateName } from "@/store/capabilities";
import { newDraftHost } from "@/store/draftHosts";
import { LOCAL_ENVIRONMENT_ID } from "@/store/environments";
import { focusNeedsRuns, isOnlyFocus, projectCount, surfaceProjectKey } from "@/store/projectFocus";
import { activeSurface, surfaceAgent, surfaceRepoPath } from "@/store/surface";
import type { RightPanelTab } from "@/store/types";
import { isTypingTarget } from "@/util/hooks";
import {
  effectiveCombos,
  formatCombo,
  GLOBAL_SHORTCUTS,
  matchesCombo,
  SHORTCUT_BY_ID,
} from "./keymap";

/** The first chord bound to shortcut `id`, written for the platform — for the
 *  tooltips and hints that advertise a key, so a rebinding shows up wherever
 *  the default used to. Empty for an unknown id. */
export function useShortcutKeys(id: string): string {
  const overrides = useAppStore((s) => s.shortcutOverrides);
  const shortcut = SHORTCUT_BY_ID[id];
  const combo = shortcut ? effectiveCombos(shortcut, overrides)[0] : undefined;
  return combo ? formatCombo(combo) : "";
}

/** The store as the host on screen sees it: a chord acts on whatever the user
 *  is looking at. */
const onScreen = (): AppState => hostStore(useAppStore.getState().activeEnvironmentId).getState();

/** One global shortcut's behavior. `whileTyping` lets it fire with a text field
 *  focused; the default skips it there, for chords the field itself uses
 *  (⌘⌫ deletes a line, Esc closes an autocomplete) or that would be a surprise
 *  mid-sentence (⌘N). */
interface Action {
  run: () => void;
  whileTyping?: boolean;
}

/** Where ⌘N starts an agent: the project an agent was last started in, else
 *  the one in front (`surfaceRepoPath`). Shared with the palette's "New agent"
 *  row, whose hint names the project before it is pressed. */
export function newAgentRepoPath(s: AppState): string | undefined {
  const repos = s.workspace?.repos ?? [];
  const recent = s.lastRepoPath && repos.includes(s.lastRepoPath) ? s.lastRepoPath : undefined;
  return recent ?? surfaceRepoPath(s);
}

/** Open a new agent draft on `repoPath`, a repo of the host `s` is the view of:
 *  in This Mac's scope for a project This Mac has, whichever host is on
 *  screen (the run-target picker then decides where it runs), else in that
 *  host's own. The palette's "New agent in…" goes by the same rule
 *  (`newDraftHost`). */
function openAgentDraft(s: AppState, repoPath: string): void {
  const where = newDraftHost(
    useAppStore.getState().workspace?.projects ?? [],
    s.workspace?.projects ?? [],
    s.activeEnvironmentId,
    repoPath,
  );
  onHost(where.hostId, (h) => void h.createDraft(where.repoPath));
}

/** Reveal the sidebar if it is collapsed, then run `fn` once it has mounted. */
function withSidebar(s: AppState, fn: () => void) {
  if (s.leftCollapsed) {
    s.toggleLeft();
    requestAnimationFrame(fn);
  } else {
    fn();
  }
}

/** Show one right-rail tab for the open agent, opening the rail if hidden. A
 *  tab whose feature is off in Settings › Layout is not there to show. "git"
 *  is the Code tab with git unfolded, so it goes by the Code feature. */
function showPanel(tab: RightPanelTab, feature: keyof FeatureFlags, gate?: GateName) {
  const s = onScreen();
  const agent = surfaceAgent(s);
  if (!agent || !s.features[feature]) return;
  // The rail drops a tab the environment can't serve (see RightPanel); the
  // shortcut must not open the rail onto a different tab in its place.
  if (gate && activeGateReason(gate)) return;
  s.setRightPanelTab(agent.id, tab);
  if (s.rightCollapsed) s.toggleRight();
}

/** Leave every full-screen surface and popover for whatever is beneath. The
 *  palette closes too: a command that navigates has nothing to come back to. */
export function closeScreens(s: AppState) {
  s.togglePalette(false);
  s.toggleHistory(false);
  s.toggleSettings(false);
  s.toggleLimitsPopover(false);
  s.closeSettingsScreen();
  s.closeProjectScreen();
  s.closeUsageScreen();
}

/** Open the current project's roadmap or settings; pressed with that view in
 *  front, leave it. The store refuses the roadmap on an environment without
 *  one. */
function toggleProjectView(view: "roadmap" | "settings") {
  const s = onScreen();
  const surface = activeSurface(s);
  const repo = surfaceRepoPath(s);
  if (surface.kind === "project" && surface.view === view) s.closeProjectScreen();
  else if (repo && view === "roadmap") s.openRoadmap(repo);
  else if (repo) s.openProjectSettings(repo);
}

/** Narrow the sidebar to the project in front; with the sidebar already on
 *  that project alone, back to all of them. The workflow runs are fetched
 *  only when the answer turns on them (see `store/projectFocus`), so the
 *  usual press stays synchronous. */
async function toggleProjectFocus() {
  const runs = focusNeedsRuns(onScreen())
    ? await activeEngine.api.wfListRuns().catch(() => [])
    : [];
  const s = onScreen();
  const key = surfaceProjectKey(s, runs);
  if (!key || projectCount(s, runs) < 2) return;
  withSidebar(s, () => s.setProjectFocus(isOnlyFocus(s, key) ? [] : [key]));
}

const ACTIONS: Record<string, Action> = {
  palette: { whileTyping: true, run: () => onScreen().togglePalette() },
  search: {
    run: () => {
      // The input mounts with the sidebar, so the focus waits a frame for it.
      withSidebar(onScreen(), () => document.getElementById("sidebar-search")?.focus());
    },
  },
  focusProject: { whileTyping: true, run: () => void toggleProjectFocus() },
  // Over the sidebar's own rows, so search, folding and closed groups apply
  // exactly as they do to ↑/↓ — which means the sidebar has to be on screen.
  prevAgent: {
    whileTyping: true,
    run: () => withSidebar(onScreen(), () => stepSelection(-1)),
  },
  nextAgent: {
    whileTyping: true,
    run: () => withSidebar(onScreen(), () => stepSelection(1)),
  },
  // Home is This Mac's: a paired host's work is reached through its rows.
  home: {
    whileTyping: true,
    run: () => {
      closeScreens(onScreen());
      onHost(LOCAL_ENVIRONMENT_ID, (s) => s.selectAgent(null));
    },
  },
  // Not while typing: Ctrl+Y is redo in a text field on Windows and Linux.
  history: { run: () => onScreen().toggleHistory() },
  usage: {
    whileTyping: true,
    run: () => {
      const s = onScreen();
      if (s.usageScreenOpen) s.closeUsageScreen();
      else s.openUsageScreen();
    },
  },
  limits: { whileTyping: true, run: () => onScreen().toggleLimitsPopover() },
  quickSettings: { whileTyping: true, run: () => onScreen().toggleSettings() },
  roadmap: { whileTyping: true, run: () => toggleProjectView("roadmap") },
  projectSettings: { whileTyping: true, run: () => toggleProjectView("settings") },
  shortcuts: {
    whileTyping: true,
    run: () => onScreen().openSettingsScreen("shortcuts"),
  },
  escape: { run: () => closeScreens(onScreen()) },

  newAgent: {
    run: () => {
      const s = onScreen();
      const active = newAgentRepoPath(s);
      if (!active) return;
      // A draft selects itself but does not leave Settings or a project
      // page; close them so the composer is in front, not behind.
      closeScreens(s);
      openAgentDraft(s, active);
    },
  },
  // The sidebar's own popover, so This Mac's, whichever host is on screen.
  addProject: {
    whileTyping: true,
    run: () => {
      closeScreens(onScreen());
      const s = useAppStore.getState();
      withSidebar(s, () => useAppStore.getState().openAddProject());
    },
  },
  focusComposer: {
    whileTyping: true,
    run: () => {
      document
        .querySelector<HTMLTextAreaElement>("textarea.composer-input:not([disabled])")
        ?.focus();
    },
  },
  openInEditor: {
    whileTyping: true,
    run: () => {
      const s = onScreen();
      const agent = surfaceAgent(s);
      if (agent)
        void openInPreferredEditor(activeEngine.api, agent).catch((e) => s.setLastError(String(e)));
    },
  },
  stopAgent: {
    whileTyping: true,
    run: () => {
      const s = onScreen();
      const agent = surfaceAgent(s);
      if (agent && (agent.status === "running" || agent.status === "spawning"))
        void s.stop(agent.id);
    },
  },
  // The store checks the agent can compact now (provider, idle).
  compactAgent: {
    whileTyping: true,
    run: () => {
      const s = onScreen();
      const agent = surfaceAgent(s);
      if (agent) void s.compactAgent(agent.id);
    },
  },
  archiveAgent: {
    run: () => {
      const s = onScreen();
      const agent = surfaceAgent(s);
      // The same states the sidebar row offers Archive for.
      if (agent && ["idle", "stopped", "error"].includes(agent.status)) void s.archive(agent.id);
    },
  },

  toggleSidebar: { whileTyping: true, run: () => onScreen().toggleLeft() },
  togglePanel: { whileTyping: true, run: () => onScreen().toggleRight() },
  panelCode: { whileTyping: true, run: () => showPanel("code", "code") },
  panelGit: { whileTyping: true, run: () => showPanel("git", "code") },
  panelRun: { whileTyping: true, run: () => showPanel("run", "preview", "runScripts") },
  panelTerminal: { whileTyping: true, run: () => showPanel("term", "terminal", "sideShell") },
  toggleTheme: {
    whileTyping: true,
    run: () => {
      const s = onScreen();
      s.setTheme(s.theme === "dark" ? "light" : "dark");
    },
  },
};

/** Run the global shortcut `id` as if its chord had been pressed — the command
 *  palette's way of offering every shortcut as a row, so a row and its chord
 *  can never do two different things. Unknown ids do nothing. */
export function runShortcutAction(id: string): void {
  ACTIONS[id]?.run();
}

/** Window-level keyboard shortcuts. The chords come from `util/keymap.ts` (what
 *  Settings › Shortcuts lists); this maps each id to what it does. Registered
 *  once — every action reads the store when it fires, and asks `store/surface`
 *  what is in front rather than keeping its own idea of it. */
export function useGlobalShortcuts() {
  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      const typing = isTypingTarget(e.target);
      const { shortcutOverrides: overrides, paletteOpen } = onScreen();
      for (const shortcut of GLOBAL_SHORTCUTS) {
        if (!effectiveCombos(shortcut, overrides).some((c) => matchesCombo(e, c))) continue;
        // With the palette up, the only chord that acts is the one that
        // closes it; everything else is the palette's own (its rows carry
        // these same actions), and a ⌘N under it would open a draft beneath.
        if (paletteOpen && shortcut.id !== "palette") return;
        const action = ACTIONS[shortcut.id];
        if (!action || (typing && !action.whileTyping)) return;
        // A popover, menu or modal on top owns Escape: it closes, and the
        // screen underneath stays for the next press.
        if (shortcut.id === "escape" && escapeTaken(e)) return;
        // Escape is a signal other layers (menus, search) also listen for;
        // claiming it would stop theirs.
        if (shortcut.id !== "escape") e.preventDefault();
        action.run();
        return;
      }
    };
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, []);
}
