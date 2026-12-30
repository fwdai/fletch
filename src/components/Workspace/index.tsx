import { PanelToggle } from "@/components/PanelToggle";
import { providerLabel } from "@/data/providers";
import { EMPTY_AGENTS, useAppStore } from "@/store";
import { connectionLabel, useHostEntry } from "@/store/capabilities";
import { RunView } from "@/workflows/run/RunView";
import { ChatView } from "./ChatView";
import { EmptyWorkspace } from "./EmptyWorkspace";
import { Home } from "./Home";
import { LaunchBanner } from "./LaunchBanner";
import { SubagentThreadView } from "./SubagentThread";
import { WorkspaceHeader } from "./WorkspaceHeader";

/** Center pane orchestrator. Decides whether to show: a draft empty
 *  state, the chat view, or a fallback placeholder. */
export function Workspace() {
  const workspace = useAppStore((s) => s.workspace);
  const environment = useHostEntry();
  const agents = useAppStore((s) => s.workspace?.agents ?? EMPTY_AGENTS);
  const selectedId = useAppStore((s) => s.selectedAgentId);
  // A hidden, surface-owned chat opened on purpose (the local reviewer's
  // transcript, from the Git panel's Review row) has no sidebar row but is
  // registered off-sidebar, so it renders here like any other agent.
  const offSidebar = useAppStore((s) => (selectedId ? s.offSidebarAgents[selectedId] : undefined));
  const selectedRunId = useAppStore((s) => s.selectedRunId);
  const drafts = useAppStore((s) => s.drafts);
  const activeDraftId = useAppStore((s) => s.activeDraftId);
  const openThread = useAppStore((s) => s.openThread);

  const draft = activeDraftId ? drafts.find((d) => d.id === activeDraftId) : null;
  // Only surface the draft while its repo is still pinned; a draft stranded on a
  // deleted/relocated project falls through to the normal view instead of
  // showing a ghost composer for a project that's gone.
  const draftRepoLive =
    draft && (workspace?.projects.some((p) => p.path === draft.repoPath) ?? false);
  if (draft && draftRepoLive) return <EmptyWorkspace draft={draft} key={draft.id} />;

  // A selected workflow run takes the center pane.
  if (selectedRunId) {
    return <RunView id={selectedRunId} key={selectedRunId} />;
  }

  // No agent selected → Home. The bare "Loading…" placeholder stands only
  // until the workspace connects.
  const agent = agents.find((a) => a.id === selectedId) ?? offSidebar;
  if (!workspace) {
    // A paired host that is not reachable has nothing to show and no reason to
    // pretend it is still loading: this says which host it is and what is
    // wrong with it. Never a spinner the user waits out.
    const offline = environment.kind === "remote" && environment.connection !== "connected";
    return (
      <div className="pane center">
        <div className="center-h flex-center">
          <PanelToggle side="left" />
        </div>
        {offline ? (
          <Placeholder title={environment.name} body={connectionLabel(environment)} />
        ) : (
          <Placeholder title="Loading…" body="Connecting to Fletch…" />
        )}
      </div>
    );
  }
  if (!agent) return <Home />;

  // A sub-agent thread of this agent takes the pane over — header and body —
  // and is keyed by its path so stepping between threads remounts the log
  // (fresh bottom-pin, fresh fade) the way switching agents does.
  const thread = openThread?.agentId === agent.id ? openThread : null;
  if (thread) {
    return (
      <div className="pane center fade-in" key={agent.id}>
        <SubagentThreadView key={thread.path.join("/")} agent={agent} path={thread.path} />
      </div>
    );
  }

  return (
    <div className="pane center fade-in" key={agent.id}>
      <WorkspaceHeader agent={agent} />
      {agent.status === "error" && <LaunchBanner agent={agent} />}
      <SyncHealthBanner agentId={agent.id} />
      <ChatView agent={agent} />
    </div>
  );
}

/** Non-blocking notice that this session's on-disk transcript couldn't be read
 *  at turn-end — the vendor CLI moved its files (`no_root`), reshaped them
 *  (`format_drift`), they were unreadable (`read_error`), or a read failed
 *  partway so the tail may be missing (`partial_read`) — newly-written history
 *  may not persist. Worded as degraded, not broken: the app still renders the
 *  turn from its live-compiled stream. Only present while the store holds a
 *  degraded status for the agent (cleared by a `healthy` sync-health event). */
function SyncHealthBanner({ agentId }: { agentId: string }) {
  const health = useAppStore((s) => s.syncHealth[agentId]);
  if (!health) return null;
  const provider = providerLabel(health.provider);
  const partial = health.status === "partial_read";
  return (
    <div className="drift-banner flex-center" role="status">
      <div className="crash-text">
        <span className="drift-title">
          {partial ? "Couldn't read some chat history" : "Couldn't read chat history"}
        </span>
        <span className="crash-detail">
          {partial
            ? `Fletch could only read part of this session's history from the ${provider} CLI — some new history may not be saved. The conversation you see is still up to date.`
            : `Fletch couldn't read this session's history from the ${provider} CLI — new history for this session may not be saved. The conversation you see is still up to date.`}
        </span>
      </div>
    </div>
  );
}

function Placeholder({ title, body }: { title: string; body: string }) {
  return (
    <div className="empty-msg" style={{ margin: "auto", maxWidth: 320 }}>
      <div className="et">{title}</div>
      <div>{body}</div>
    </div>
  );
}
