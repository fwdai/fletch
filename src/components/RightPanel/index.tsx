import type { AgentRecord } from "@/api";
import { Icon, type IconName } from "@/components/Icon";
import { useAppStore } from "@/store";
import { useGate } from "@/store/capabilities";
import type { RightPanelTab as TabId } from "@/store/types";
import { CodePanel } from "./Code";
import { RunPanel } from "./RunPanel";
import { TermPanel } from "./TermPanel";

interface Tab {
  id: TabId;
  label: string;
  icon: IconName;
  count?: number;
  /** Show a pulsing green "live" dot on the tab (e.g. the Run tab while the
   *  project's app is up), so activity is visible from any other tab. */
  live?: boolean;
}

/** Right rail: tabs for Code / Run / Terminal (each feature-flagged in
 *  settings). The Code tab unifies the list of the agent's changes, each with
 *  its diff, with the file explorer/editor, and carries git beneath them. */
export function RightPanel({ agent }: { agent: AgentRecord }) {
  const features = useAppStore((s) => s.features);
  // Tab badge: the files with uncommitted changes. Prefer the live file list
  // from `gitStates`; fall back to `gitShortstats` (refreshed at 5s app-wide)
  // so the badge is still meaningful before the first full read.
  const gitFiles = useAppStore(
    (s) => s.gitStates[agent.id]?.files.length ?? s.gitShortstats[agent.id]?.file_count ?? 0,
  );
  // Live run state (setup or running) → the Run tab shows a green dot, matching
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

  const tabs: Tab[] = [
    features.code && { id: "code", label: "Code", icon: "code", count: gitFiles },
    features.run && !runGate && { id: "run", label: "Run", icon: "play", live: runActive },
    features.terminal && !shellGate && { id: "term", label: "Terminal", icon: "terminal" },
  ].filter(Boolean) as Tab[];

  // The store remembers the tab per agent, so switching back to an agent lands
  // on the tab it was on — and ⌘1–⌘4 can pick one from anywhere. A remembered
  // tab may no longer be offered: its feature was switched off, or the host
  // cannot run it. Fall back to the first tab rather than an empty body.
  // "git" is not a tab of its own: it is the Code tab with git unfolded.
  const savedTab = useAppStore((s) => s.rightPanelTabs[agent.id]);
  const setRightPanelTab = useAppStore((s) => s.setRightPanelTab);
  const selectTab = (id: TabId) => setRightPanelTab(agent.id, id);
  const gitOpen = savedTab === "git";
  const wanted = gitOpen ? "code" : savedTab;
  const shown = wanted && tabs.some((t) => t.id === wanted) ? wanted : (tabs[0]?.id ?? "code");

  if (tabs.length === 0) {
    return (
      <div className="empty-msg" style={{ margin: "auto" }}>
        <div className="et">No side panels enabled</div>
        <div>
          Turn on Code, Run, or Terminal in <span style={{ color: "var(--accent)" }}>Settings</span>
          .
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
              // A click on the tab already shown leaves what is unfolded in it.
              onClick={() => shown !== t.id && selectTab(t.id)}
            >
              <Icon name={t.icon} />
              {t.label}
              {t.count != null && t.count > 0 && <span className="count text-xs">{t.count}</span>}
              {t.live && <span className="r-tab-live-dot" />}
            </button>
          ))}
        </div>
      </div>
      <div className="right-body">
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
