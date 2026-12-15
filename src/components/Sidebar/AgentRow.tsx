import type { KeyboardEvent, MouseEvent } from "react";
import { useId, useRef, useState } from "react";
import { contextPercent, resolveContextWindow } from "@/adapters/usage";
import type { AgentRecord, AgentStatus, RoadmapItem } from "@/api";
import { HostChip } from "@/components/HostChip";
import { Icon } from "@/components/Icon";
import { ProviderIcon } from "@/components/ProviderIcon";
import { Badge } from "@/components/ui/Badge";
import { WorkGlyph } from "@/components/WorkGlyph";
import { providerChip, providerLabel } from "@/data/providers";
import { spawnStageLabel } from "@/data/spawnStage";
import { isAgentBusy } from "@/helpers";
import type { DraftAgent } from "@/store";
import { useAppStore } from "@/store";
import { formatAge, formatElapsed } from "@/util/format";
import { useMinuteClock } from "@/util/hooks";
import { useAgentPrs } from "@/util/prState";
import { WORK_STATE_LABEL, type WorkState } from "@/workState";
import { AgentDetailsPopover, type AgentStats } from "./AgentDetailsPopover";
import { SubagentRow } from "./SubagentRow";
import { deriveSubagentChildren } from "./subagentChildren";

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
  /** The roadmap item the agent is stamped on, if any (`useItemsByAgent`). */
  item?: RoadmapItem;
  /** Where its work stands (`useWorkOrder`), for the glyph. */
  state: WorkState;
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

function RealRow({ agent, item, state, active, onClick }: RealRowProps) {
  const usage = useAppStore((s) => s.usage[agent.id]);
  // Every PR across the agent's repos — each checkout's whole set, since
  // sub-agents each open their own — with the persisted database snapshot as
  // fallback, so a merged badge survives restarts, offline stretches, and
  // broken checkouts. Each carries the CI rollup the fleet seed
  // (loadAllPrStatus) or the host watcher's events recorded for it. The
  // details card shows the set; the sub-agent rows each claim their share.
  const agentPrs = useAgentPrs(agent);
  const pending = useAppStore((s) => s.pendingToolUse[agent.id]);
  // Which step a fresh spawn is on, from `agent:spawn-progress`. Absent for
  // anything but a spawn this client watched.
  const spawnStage = useAppStore((s) => s.spawnStage[agent.id]);
  const stop = useAppStore((s) => s.stop);
  const archive = useAppStore((s) => s.archive);
  const now = useMinuteClock();
  // The details card is open while the glyph is hovered or holds keyboard
  // focus. Focus a click put there does not count: the pointer is already
  // over the glyph, and the card would otherwise stay up after it leaves.
  const [hovered, setHovered] = useState(false);
  const [focused, setFocused] = useState(false);
  const byPointer = useRef(false);
  const detailsOpen = hovered || focused;
  const detailsId = useId();
  const glyphRef = useRef<HTMLButtonElement>(null);
  // Backgrounded sub-agents outlive the main turn: the agent reads `idle` while
  // they keep working, and a failure among them is otherwise invisible from
  // here. The per-agent map is selected whole (a stable reference) and the
  // derivation runs outside the selector.
  const tasks = useAppStore((s) => s.backgroundTasks[agent.id]);
  const subagents = deriveSubagentChildren(tasks, now);
  const subRunning = subagents.filter((c) => c.running).length;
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

  // The row leads with what the agent is doing: the roadmap item it is working,
  // in the board's words, when it is stamped on one; else its own title once it
  // has set one (see the `set_title` mailbox op), else the first line of the
  // user's prompt in the draft's muted style. The item's code and the codename
  // are on the details card — handles, not what anyone scans the list by.
  const title = item?.title || agent.title || firstShort(agent.task) || "Untitled";
  const untitled = !item && !agent.title;
  const age = formatAge(agent.created_at, now);
  // A spawn has no title of its own yet, so the step it is on says what is
  // happening.
  const stage = agent.status === "spawning" ? spawnStageLabel(spawnStage) : undefined;
  // The turn reads as working by the same measure the chat goes by
  // (`isAgentBusy`): the host's status, a turn it has opened but not yet
  // started running (the checkpoint and wake ahead of a box agent's prompt),
  // and this client's own unanswered send. An idle agent whose sub-agents are
  // still at it is working too: its glyph says idle, its title shimmers.
  const busy = useAppStore((s) => isAgentBusy(s, agent.id, agent.status));
  const working = busy || subRunning > 0;
  // The agent has paused on a question/plan tool and is waiting for a human
  // answer (AskUserQuestion / ExitPlanMode). Status stays `running`, so this
  // separate signal is what distinguishes "the ball's in your court" from
  // "still thinking". Mirrors ChatView's `awaitingInput`.
  const awaiting = working && !!pending && Object.keys(pending).length > 0;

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
        className={`agent one-line ${highlighted ? "active" : ""} ${awaiting ? "awaiting" : ""}`}
        role="button"
        tabIndex={0}
        aria-current={highlighted ? "page" : undefined}
        onClick={onClick}
        onKeyDown={(e) => activateOnKey(e, onClick)}
      >
        {/* One line: where the work stands, what it is, since when. The glyph
            is the row's one way to everything else, on the details card: the
            state and why, the ticket, codename and branch, what came of it,
            the sandbox, the agent in it and what it has used. A button, so
            the card opens from the keyboard as it does on hover (Escape puts
            it away) and is read as the glyph's description. A click on it
            selects the row like a click anywhere else on the row. */}
        <div className="agent-row flex-center">
          <button
            ref={glyphRef}
            type="button"
            className="ag-glyph has-details"
            aria-label={`${WORK_STATE_LABEL[state]}: details of ${title}`}
            aria-expanded={detailsOpen}
            aria-describedby={detailsOpen ? detailsId : undefined}
            onMouseEnter={() => setHovered(true)}
            onMouseLeave={() => setHovered(false)}
            onMouseDown={() => {
              byPointer.current = true;
            }}
            onFocus={() => {
              if (!byPointer.current) setFocused(true);
            }}
            onBlur={() => {
              byPointer.current = false;
              setFocused(false);
            }}
            onKeyDown={(e) => {
              if (e.key !== "Escape" || !detailsOpen) return;
              e.stopPropagation();
              setHovered(false);
              setFocused(false);
            }}
          >
            <WorkGlyph state={state} />
            {detailsOpen && (
              <AgentDetailsPopover
                id={detailsId}
                agent={agent}
                state={state}
                item={item}
                prs={agentPrs}
                subagents={subagents}
                stats={stats}
                anchorRef={glyphRef}
              />
            )}
          </button>
          <span
            className={`ag-name ag-title ${untitled ? "ag-name-draft" : ""} ${working && !awaiting ? "shimmer" : ""}`}
            // Native title, as on SubagentRow: the row truncates, and the
            // hover-delayed browser tooltip recovers the full text without
            // firing the app tooltip on every pass over the row.
            title={item ? `${item.code} ${title}` : title}
          >
            {title}
          </span>
          {stage && <span className="ag-quiet ag-stage">{stage}</span>}
          <HostChip />
          <span className="ag-slot iflex-center">
            <span className="ag-meta inline">
              {agent.status === "error" && <Badge variant="err">error</Badge>}
              <span className="ag-quiet">{age}</span>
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
      className={`agent one-line ${active ? "active" : ""}`}
      role="button"
      tabIndex={0}
      aria-current={active ? "page" : undefined}
      onClick={onClick}
      onKeyDown={(e) => activateOnKey(e, onClick)}
    >
      {/* What will run it stands where a real row's state glyph does: a draft
          has no work yet. The codename is the title's hover text, and the
          paired host it will spawn on, if any, follows the title. */}
      <div className="agent-row flex-center">
        <span className="ag-glyph">
          {workflow ? (
            <span className="ag-prov-chip tip" data-tip="Workflow run">
              <Icon name="combine" size={12} />
            </span>
          ) : (
            <span className="ag-prov-chip tip" data-tip={providerLabel(draft.provider)}>
              <ProviderIcon slug={draft.provider} {...providerChip(draft.provider)} size={12} />
            </span>
          )}
        </span>
        <span className="ag-name ag-title ag-name-draft" title={draft.name}>
          {workflow ? "Describe the run…" : "Define task…"}
        </span>
        <HostChip />
        <span className="ag-slot iflex-center">
          <span className="ag-meta inline">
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
    </div>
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
