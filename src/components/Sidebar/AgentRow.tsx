import type { KeyboardEvent, MouseEvent } from "react";
import { useRef, useState } from "react";
import { contextPercent, resolveContextWindow } from "@/adapters/usage";
import type { AgentRecord, AgentStatus, ShortStats } from "@/api";
import { HostChip } from "@/components/HostChip";
import { Icon } from "@/components/Icon";
import { ProviderIcon } from "@/components/ProviderIcon";
import { IsolationIcon } from "@/components/TitleBar/WorkspaceStatus/IsolationIcon";
import { shownIsolation } from "@/components/TitleBar/WorkspaceStatus/isolation";
import { Badge } from "@/components/ui/Badge";
import { providerChip, providerLabel } from "@/data/providers";
import { spawnStageLabel } from "@/data/spawnStage";
import { isAgentBusy } from "@/helpers";
import { needsSignIn, SIGN_IN_TO_CONTINUE } from "@/helpers/signIn";
import type { DraftAgent } from "@/store";
import { useAppStore } from "@/store";
import { formatAge, formatElapsed } from "@/util/format";
import { useMinuteClock } from "@/util/hooks";
import { useAgentPrs } from "@/util/prState";
import { AgentDetailsPopover, type AgentStats } from "./AgentDetailsPopover";
import { type AutopilotSignal, autopilotSignal, autopilotTip } from "./autopilotSignal";
import { PrPill } from "./PrPill";
import { SubagentRow } from "./SubagentRow";
import { deriveSubagentChildren, failedTip, runningTip } from "./subagentChildren";

/** The agent rows carry nested buttons (stop/archive/discard), so they can't be
 *  a `<button>`; they use `role="button"` + this handler to stay keyboard
 *  operable (Enter/Space activates the row like a click). */
function activateOnKey(e: KeyboardEvent, fn: () => void) {
  // Ignore key events that bubbled up from a nested control (stop/archive/
  // discard) — otherwise pressing Space/Enter on those buttons would also
  // select the row (and Discard would select a draft as it's removed).
  if (e.target !== e.currentTarget) return;
  if (e.key === "Enter" || e.key === " ") {
    e.preventDefault();
    fn();
  }
}

interface RealRowProps {
  kind: "real";
  agent: AgentRecord;
  active: boolean;
  onClick: () => void;
}
interface DraftRowProps {
  kind: "draft";
  draft: DraftAgent;
  active: boolean;
  onClick: () => void;
}

type Props = RealRowProps | DraftRowProps;

export function AgentRow(props: Props) {
  if (props.kind === "draft") return <DraftRow {...props} />;
  return <RealRow {...props} />;
}

// ── real agent ───────────────────────────────────────────────────────────────

function RealRow({ agent, active, onClick }: RealRowProps) {
  const usage = useAppStore((s) => s.usage[agent.id]);
  // Every PR across the agent's repos — each checkout's whole set, since
  // sub-agents each open their own — with the persisted database snapshot as
  // fallback, so a merged badge survives restarts, offline stretches, and
  // broken checkouts. Each carries the CI rollup the fleet seed
  // (loadAllPrStatus) or the host watcher's events recorded for it.
  const agentPrs = useAgentPrs(agent);
  const shortstats = useAppStore((s) => s.gitShortstats[agent.id]);
  const unseen = useAppStore((s) => s.unseenResults[agent.id] ?? false);
  // Autopilot across the agent's checkouts, rolled up to the one mark the row has
  // room for (see autopilotSignal for the precedence). Until now enrollment was
  // only visible after selecting the agent and unfolding git in the Code tab,
  // so a fleet quietly working on itself looked identical to a fleet doing
  // nothing. The map
  // is selected whole — a stable reference — and the derivation runs outside
  // the selector.
  const autopilotStates = useAppStore((s) => s.autopilot);
  const autopilot = autopilotSignal(autopilotStates, agent.id);
  // Dev-server state for this checkout — orthogonal to the agent's turn status,
  // so it shows as its own play chip beside the identity chip, not among the
  // activity cues (rail / loader / shimmer). Fed by the app-wide `run:state`
  // subscription (see store/eventListeners.ts), so it stays correct from any tab.
  const runLive = useAppStore((s) => {
    const phase = s.runs[agent.id]?.phase;
    return phase === "setup" || phase === "running";
  });
  // The port on this Mac that reaches the dev server, once the backend has
  // one — surfaced in the running chip's tooltip (":port").
  const runPort = useAppStore((s) => s.runs[agent.id]?.port ?? null);
  const pending = useAppStore((s) => s.pendingToolUse[agent.id]);
  // Where the agent is confined, as the title bar shows it for the selected
  // workspace: only a box agent has a phase, and a workspace on the move shows
  // where it is going.
  const boxPhase = useAppStore((s) => s.boxStates[agent.id]?.phase);
  const movingTo = useAppStore((s) => s.movingWorkspace[agent.id] ?? null);
  const cloudProviders = useAppStore((s) => s.cloudProviders);
  // Which step a fresh spawn is on, from `agent:spawn-progress` — the loader's
  // tooltip. Absent for anything but a spawn this client watched.
  const spawnStage = useAppStore((s) => s.spawnStage[agent.id]);
  const stop = useAppStore((s) => s.stop);
  const archive = useAppStore((s) => s.archive);
  const now = useMinuteClock();
  const [detailsOpen, setDetailsOpen] = useState(false);
  const sandboxRef = useRef<HTMLSpanElement>(null);
  // Backgrounded sub-agents outlive the main turn: the agent reads `idle` while
  // they keep working, and a failure among them is otherwise invisible from
  // here. Same read pattern as autopilot — the per-agent map is selected whole
  // (a stable reference) and the derivation runs outside the selector.
  const tasks = useAppStore((s) => s.backgroundTasks[agent.id]);
  const subagents = deriveSubagentChildren(tasks, now);
  const subRunning = subagents.filter((c) => c.running).length;
  const subFailed = subagents.filter((c) => c.failed).length;
  // One highlight per selection: while the pane shows a sub-agent thread that
  // has a child row here, that row is the active one and this row steps back.
  // A thread with no child row (a finished sub-agent opened from the chat)
  // leaves the highlight on this row — the selection is still this agent.
  const openThreadRoot = useAppStore((s) =>
    s.openThread?.agentId === agent.id ? s.openThread.path[0] : undefined,
  );
  const childActive =
    openThreadRoot !== undefined && subagents.some((c) => c.task.toolUseId === openThreadRoot);
  const highlighted = active && !childActive;

  // The row leads with what the agent is doing: its own title once it has set
  // one (see the `set_title` mailbox op), else the first line of the user's
  // prompt in the draft's muted style. The codename moves to the subtitle —
  // still the handle for the branch and for talking about the agent, but not
  // what anyone scans the list by.
  const title = agent.title || firstShort(agent.task) || "Untitled";
  const untitled = !agent.title;
  const age = formatAge(agent.created_at, now);
  // The turn reads as working by the same measure the chat goes by
  // (`isAgentBusy`): the host's status, a turn it has opened but not yet
  // started running (the checkpoint and wake ahead of a box agent's prompt),
  // and this client's own unanswered send. An idle agent whose sub-agents are
  // still at it is working too.
  const busy = useAppStore((s) => isAgentBusy(s, agent.id, agent.status));
  const working = busy || subRunning > 0;
  // The agent has paused on a question/plan tool and is waiting for a human
  // answer (AskUserQuestion / ExitPlanMode). Status stays `running`, so this
  // separate signal is what distinguishes "the ball's in your court" from
  // "still thinking". Mirrors ChatView's `awaitingInput`.
  const awaiting = working && !!pending && Object.keys(pending).length > 0;
  // Its session expired and only its user can sign in again: the ball is in
  // their court here too, and nothing failed.
  const signIn = needsSignIn(agent);
  const failed = agent.status === "error" && !signIn;

  const catalog = useAppStore((s) => s.modelCatalog);
  // Both gauges resolve the window the same way — provider-reported, else the
  // catalog entry for the turn's model, else a default. Shared so the sidebar
  // and the composer can't disagree about the denominator.
  const contextWindow = resolveContextWindow(usage, catalog);
  const pct = contextPercent(usage, contextWindow);
  const stats: AgentStats = {
    launched: age || "just now",
    runtime: liveRuntime(agent.created_at, now, agent.status),
    contextTokens: pct == null ? null : usage?.context.tokens,
    contextWindow,
    contextPct: pct,
    contextState: usage?.context.state ?? "unknown",
    // Fresh input and output only — matching the composer gauge's headline.
    // Cumulative cache read balloons (the same cached prefix re-read every
    // turn), so it belongs in the full breakdown, not a two-number summary.
    totalInput: usage ? usage.spend.tokens.input : null,
    totalOutput: usage ? usage.spend.tokens.output : null,
    costUsd: usage?.spend.costUsd ?? null,
  };

  // Stop where the chat's composer offers it: for the whole of a busy turn.
  const stoppable = busy;
  const archivable =
    !busy && (agent.status === "idle" || agent.status === "stopped" || agent.status === "error");

  // The status rail doubles as the left spine: colored for live/terminal
  // states, purple once every PR of the set merged, everything else is a
  // faint grey. A pending question outranks the plain running green — amber
  // says "you".
  const allMerged = agentPrs.length > 0 && agentPrs.every((e) => e.state.state === "merged");
  const railClass = awaiting
    ? "wait"
    : working
      ? "run"
      : signIn
        ? "wait"
        : failed
          ? "err"
          : allMerged
            ? "merged"
            : "idle";

  const hasChanges = !!shortstats && (shortstats.additions > 0 || shortstats.deletions > 0);

  const onStop = (e: MouseEvent) => {
    e.stopPropagation();
    stop(agent.id);
  };
  const onArchive = (e: MouseEvent) => {
    e.stopPropagation();
    archive(agent.id);
  };

  return (
    <>
      <div
        className={`agent ${highlighted ? "active" : ""} ${awaiting ? "awaiting" : ""}`}
        role="button"
        tabIndex={0}
        aria-current={highlighted ? "page" : undefined}
        onClick={onClick}
        onKeyDown={(e) => activateOnKey(e, onClick)}
      >
        <span className={`ag-rail ${railClass}`} />
        <div className="agent-row flex-center">
          <span
            className={`ag-name ag-title ${untitled ? "ag-name-draft" : ""} ${working && !awaiting ? "shimmer" : ""}`}
            // Native title, as on SubagentRow: the row truncates, and the
            // hover-delayed browser tooltip recovers the full text without
            // firing the app tooltip on every pass over the row.
            title={title}
          >
            {title}
          </span>
          {runLive && (
            <span
              className="ag-run tip"
              data-tip={
                runPort != null ? `Dev server running on :${runPort}` : "Dev server running"
              }
              aria-label={
                runPort != null ? `Dev server running on port ${runPort}` : "Dev server running"
              }
            >
              <Icon name="play" size={9} />
            </span>
          )}
          <span className="ag-slot iflex-center">
            <span className={`ag-meta ${failed ? "wide" : ""}`}>
              {signIn ? (
                <span
                  className="ag-waiting tip"
                  data-tip={SIGN_IN_TO_CONTINUE}
                  aria-label={SIGN_IN_TO_CONTINUE}
                >
                  <Icon name="hand" size={12} />
                </span>
              ) : awaiting ? (
                <span
                  className="ag-waiting tip"
                  data-tip="Waiting for user input"
                  aria-label="Waiting for user input"
                >
                  <Icon name="hand" size={12} />
                </span>
              ) : (
                working && (
                  <span
                    className="ag-loader"
                    // While spawning, the spinner says which step it is on
                    // (clone, index, start…) instead of nothing at all — to
                    // the pointer via `title`, and to a screen reader via the
                    // same label, so the stage isn't mouse-only.
                    aria-label={spawnStageLabel(spawnStage) ?? "Working"}
                    title={spawnStageLabel(spawnStage)}
                  />
                )
              )}
              {agent.status === "idle" && !busy && !active && unseen && (
                <span
                  className="ag-unseen tip"
                  data-tip="New results to review"
                  aria-label="New results to review"
                />
              )}
              {failed && <Badge variant="err">error</Badge>}
            </span>
            <span className="ag-actions">
              {stoppable && !awaiting && (
                <button
                  className="ag-act iflex-center tip"
                  data-tip="Stop"
                  onClick={onStop}
                  aria-label="Stop"
                >
                  <Icon name="stop" size={11} />
                </button>
              )}
              {archivable && (
                <button
                  className="ag-act iflex-center tip"
                  data-tip="Archive"
                  onClick={onArchive}
                  aria-label="Archive"
                >
                  <Icon name="archive" size={11} />
                </button>
              )}
            </span>
          </span>
        </div>
        {/* Where it lives (sandbox + codename, as in the title bar; the glyph
            is the row's one hover target for the details: the sandbox, the
            agent in it and what it has used; then the paired host it runs on,
            if any), what came of it (PR / diff and the conditional hints),
            then since when. The glyph is 11.5px: 12 outweighs the codename's
            small text, 11 gets lost beside it. */}
        <div className="agent-sub flex-center">
          <span
            ref={sandboxRef}
            className="a-sandbox"
            onMouseEnter={() => setDetailsOpen(true)}
            onMouseLeave={() => setDetailsOpen(false)}
          >
            <IsolationIcon
              isolation={shownIsolation(agent, movingTo, cloudProviders)}
              boxPhase={boxPhase}
              moving={movingTo !== null}
              size={11.5}
            />
            {detailsOpen && (
              <AgentDetailsPopover agent={agent} stats={stats} anchorRef={sandboxRef} />
            )}
          </span>
          <span className="a-task a-codename">{agent.name}</span>
          <HostChip />
          {agentPrs.length > 0 ? (
            <PrPill prs={agentPrs} />
          ) : hasChanges ? (
            <DiffStat stats={shortstats} />
          ) : null}
          <AutopilotMark signal={autopilot} />
          {subRunning > 0 && (
            <span
              className="a-subagents tip"
              data-tip={runningTip(subagents)}
              aria-label={`${subRunning} sub-agent${subRunning === 1 ? "" : "s"} running`}
            >
              <Icon name="subagent" size={10} />
              {subRunning}
            </span>
          )}
          {subFailed > 0 && (
            <Badge
              variant="err"
              tip={failedTip(subagents)}
              label={`${subFailed} sub-agent${subFailed === 1 ? "" : "s"} failed`}
            >
              <Icon name="close" size={10} />
              {subFailed}
            </Badge>
          )}
          <span className="a-time">{age}</span>
        </div>
      </div>
      {subagents.length > 0 && (
        <div className="run-steps">
          {subagents.map((child) => (
            <SubagentRow
              key={child.task.taskId}
              agentId={agent.id}
              child={child}
              agentPrs={agentPrs}
            />
          ))}
        </div>
      )}
    </>
  );
}

// ── draft (not-yet-spawned) ──────────────────────────────────────────────────

function DraftRow({ draft, active, onClick }: DraftRowProps) {
  const removeDraft = useAppStore((s) => s.removeDraft);
  const workflow = draft.kind === "workflow";

  function onDiscard(e: React.MouseEvent) {
    e.stopPropagation();
    removeDraft(draft.id);
  }

  return (
    <div
      className={`agent ${active ? "active" : ""}`}
      role="button"
      tabIndex={0}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      onKeyDown={(e) => activateOnKey(e, onClick)}
    >
      <span className="ag-rail idle" />
      <div className="agent-row flex-center">
        <span className="ag-name ag-title ag-name-draft">
          {workflow ? "Describe the run…" : "Define task…"}
        </span>
        <span className="ag-slot iflex-center">
          <span className="ag-meta wide">
            {/* Being moved to another host, whose copy of the project is
                being made: the spawn's spinner, saying so. */}
            {draft.preparing ? (
              <span className="ag-loader" aria-label={draft.preparing} title={draft.preparing} />
            ) : (
              <Badge variant="new">new</Badge>
            )}
          </span>
          <span className="ag-actions">
            <button
              className="ag-act iflex-center tip"
              data-tip="Discard"
              onClick={onDiscard}
              aria-label="Discard"
            >
              <Icon name="close" size={11} />
            </button>
          </span>
        </span>
      </div>
      {/* No sandbox glyph yet: where a draft runs is the composer's pick until
          it spawns. What will run it sits where a real row's byline does,
          after the paired host it will spawn on, if any. */}
      <div className="agent-sub flex-center">
        <span className="a-task a-codename">{draft.name}</span>
        <HostChip />
        {workflow ? (
          <span className="ag-prov-chip tip" data-tip="Workflow run">
            <Icon name="combine" size={12} />
          </span>
        ) : (
          <span className="ag-prov-chip tip" data-tip={providerLabel(draft.provider)}>
            <ProviderIcon slug={draft.provider} {...providerChip(draft.provider)} size={12} />
          </span>
        )}
      </div>
    </div>
  );
}

// ── pieces ─────────────────────────────────────────────────────────────────

/** Autopilot's mark on the row — advisory, so it decorates the sub-row it shares
 *  with the stale/diff hints and never claims space of its own.
 *
 *  The zap is autopilot's glyph everywhere in the app, and `working` is the one
 *  thing it marks: the agent started this turn itself. What autopilot did once
 *  the turn ended is the Git panel's history, not the row's business. */
function AutopilotMark({ signal }: { signal: AutopilotSignal | null }) {
  if (!signal) return null;
  const tip = autopilotTip(signal);
  return (
    <span className="a-autopilot working tip" data-tip={tip} aria-label={tip}>
      <Icon name="zap" size={9} />
    </span>
  );
}

function DiffStat({ stats }: { stats: ShortStats }) {
  return (
    <span className="a-diff" title={`${stats.file_count} file(s) changed`}>
      {stats.additions > 0 && <span className="add">+{stats.additions}</span>}
      {stats.additions > 0 && stats.deletions > 0 && " "}
      {stats.deletions > 0 && <span className="del">−{stats.deletions}</span>}
    </span>
  );
}

// ── helpers ──────────────────────────────────────────────────────────────────

function firstShort(s: string | null | undefined, max = 36): string {
  if (!s) return "";
  const nl = s.indexOf("\n");
  const head = nl === -1 ? s : s.slice(0, nl);
  return head.length > max ? `${head.slice(0, max - 1)}…` : head;
}

function liveRuntime(iso: string, now: number, status: AgentStatus): string {
  if (status === "stopped" || status === "error") return "—";
  const t = new Date(iso).getTime();
  if (Number.isNaN(t)) return "—";
  return formatElapsed(now - t);
}
