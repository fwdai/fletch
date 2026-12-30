import { useEffect } from "react";
import type { AgentRecord } from "@/api";
import { useEngine } from "@/api/engine";
import { Icon, type IconName } from "@/components/Icon";
import { useAppStore } from "@/store";
import { useGate } from "@/store/capabilities";
import type { RightPanelTab as TabId } from "@/store/types";
import { CodePanel } from "./Code";
import { useChangedCount } from "./Code/useAgentGit";
import { RunPanel } from "./RunPanel";
import { TermPanel } from "./TermPanel";

interface Tab {
  id: TabId;
  label: string;
  icon: IconName;
  count?: number;
  /** Show a pulsing green "live" dot on the tab (e.g. the Preview tab while the
   *  project's app is up), so activity is visible from any other tab. */
  live?: boolean;
}

/** Right rail: tabs for Preview / Code / Terminal (each feature-flagged in
 *  settings). The Code tab unifies the list of the agent's changes, each with
 *  its diff, with the file explorer/editor, and carries git beneath them. */
export function RightPanel({ agent }: { agent: AgentRecord }) {
  const features = useAppStore((s) => s.features);
  // Tab badge: the files with uncommitted changes, across every checkout —
  // the same count the Code panel's Changes switch goes by.
  const gitFiles = useChangedCount(agent);
  // Live run state (setup or running) → the Preview tab shows a green dot, matching
  // the Code panel's "Live" indicator, so a running app is visible from any tab.
  const runActive = useAppStore((s) => {
    const phase = s.runs[agent.id]?.phase;
    return phase === "setup" || phase === "running";
  });

  // Both of these stream PTY output, which the protocol has no frames for yet
  // (docs/multi-host-plan.md §5.3, item 14), so neither `run_start` nor
  // `open_agent_shell` is on a host's op table. Dropped rather than disabled: a
  // tab is a place to be, and there is nothing to show inside either one.
  const runGate = useGate("runScripts");
  const shellGate = useGate("sideShell");

  // What the store holds of the app comes from events, and from the Preview
  // panel once it has been open. After a reload neither has happened, and "not
  // heard of" is not "not running": ask the host once, so an app already up
  // shows on its tab and opens the panel as any other would. `applyRunState`
  // orders the answer against events that arrive meanwhile.
  const { api } = useEngine();
  const applyRunState = useAppStore((s) => s.applyRunState);
  const previewOffered = features.preview && !runGate;
  const runKnown = useAppStore((s) => s.runs[agent.id] !== undefined);
  useEffect(() => {
    if (!previewOffered || runKnown) return;
    const id = agent.id;
    api
      .runState(id)
      .then((snapshot) => applyRunState(id, snapshot))
      // Unknown stays unknown: the panel opens as if nothing ran.
      .catch(() => {});
  }, [agent.id, previewOffered, runKnown, api, applyRunState]);

  // Preview first: what the work did comes before how it was done.
  const tabs: Tab[] = [
    previewOffered && { id: "run", label: "Preview", icon: "play", live: runActive },
    features.code && { id: "code", label: "Code", icon: "code", count: gitFiles },
    features.terminal && !shellGate && { id: "term", label: "Terminal", icon: "terminal" },
  ].filter(Boolean) as Tab[];
  // Whether Preview has anything to show yet: the app is starting or up, or
  // ran and stopped (its output, or why it failed, is still there).
  const previewHasRun = useAppStore((s) => (s.runs[agent.id]?.phase ?? "idle") !== "idle");

  // The store remembers the tab per agent, so switching back to an agent lands
  // on the tab it was on — and ⌘1–⌘4 can pick one from anywhere. A remembered
  // tab may no longer be offered: its feature was switched off, or the host
  // cannot run it. With nothing remembered (or nothing still offered), the
  // panel opens on Preview once there is something in it, and until then on
  // the tab after it rather than on an empty one.
  // "git" is not a tab of its own: it is the Code tab with git unfolded.
  const savedTab = useAppStore((s) => s.rightPanelTabs[agent.id]);
  const setRightPanelTab = useAppStore((s) => s.setRightPanelTab);
  const selectTab = (id: TabId) => setRightPanelTab(agent.id, id);
  const gitOpen = savedTab === "git";
  const wanted = gitOpen ? "code" : savedTab;
  const opening = previewHasRun ? tabs[0] : (tabs.find((t) => t.id !== "run") ?? tabs[0]);
  const shown = wanted && tabs.some((t) => t.id === wanted) ? wanted : (opening?.id ?? "code");
  // The opening tab follows the app only while nobody has touched the panel:
  // working in a tab, or clicking it, is choosing it. Otherwise the app coming
  // up would take the panel from under an open file.
  const chosen = savedTab !== undefined && shown === wanted;
  const choose = () => {
    if (!chosen) selectTab(shown);
  };

  if (tabs.length === 0) {
    return (
      <div className="empty-msg" style={{ margin: "auto" }}>
        <div className="et">No side panels enabled</div>
        <div>
          Turn on Preview, Code, or Terminal in{" "}
          <span style={{ color: "var(--accent)" }}>Settings</span>.
        </div>
      </div>
    );
  }

  return (
    <>
      <div className="right-h flex-center">
        <div className="right-tabs">
          {tabs.map((t) => (
            <button
              key={t.id}
              className={`r-tab iflex-center text-sm ${shown === t.id ? "active" : ""}`}
              // A click on the tab already shown leaves what is unfolded in it,
              // and still counts as choosing it.
              onClick={() => (shown !== t.id ? selectTab(t.id) : choose())}
            >
              <Icon name={t.icon} />
              {t.label}
              {t.count != null && t.count > 0 && <span className="count text-xs">{t.count}</span>}
              {t.live && <span className="r-tab-live-dot" />}
            </button>
          ))}
        </div>
      </div>
      <div
        className="right-body"
        onPointerDownCapture={choose}
        onClickCapture={choose}
        onKeyDownCapture={choose}
        onWheelCapture={choose}
      >
        {shown === "code" && (
          <CodePanel
            agent={agent}
            gitOpen={gitOpen}
            onGitOpen={(open) => selectTab(open ? "git" : "code")}
          />
        )}
        {shown === "run" && <RunPanel agent={agent} />}
        {shown === "term" && <TermPanel agent={agent} />}
      </div>
    </>
  );
}
