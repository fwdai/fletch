import { Icon } from "@desktop/components/Icon";
import { needsSignIn, SIGN_IN_TO_CONTINUE } from "@desktop/helpers/signIn";
import { agentTitle } from "@desktop/util/agentTitle";
import { useEffect, useRef, useState } from "react";
import { Nav, ProviderMark, Segmented } from "../../components/ui";
import { baseOf, branchOf, isBusy, STATUS_LABEL } from "../../lib/agents";
import { fmtElapsed, useElapsed } from "../../lib/hooks";
import { subagentCounts, subagentLabel } from "../../lib/subagents";
import { agentOf, projectOf, useApp, useHostNav, useHostStore } from "../../store";
import { ChangesTab } from "./ChangesTab";
import { ChatTab } from "./ChatTab";
import { Composer } from "./Composer";
import { ShipTab } from "./ShipTab";
import { useGitFollow } from "./useGitFollow";

const TABS = ["chat", "changes", "ship"] as const;
type Tab = (typeof TABS)[number];

const isTab = (value: string | undefined): value is Tab =>
  (TABS as readonly string[]).includes(value ?? "");

function SpawnPane({ task, base, branch }: { task: string; base: string; branch: string }) {
  return (
    <div className="scroll">
      <div className="spawn">
        {task && <div className="prompt rise">{task}</div>}
        <div className="steps rise">
          {[`Creating worktree from ${base}`, `Checking out ${branch}`, "Booting the agent"].map(
            (s) => (
              <div key={s} className="step on">
                <span className="ck" />
                {s}
              </div>
            ),
          )}
        </div>
      </div>
    </div>
  );
}

function Subtitle({ agentId }: { agentId: string }) {
  const agent = useHostStore((s) => agentOf(s, agentId));
  const startedAt = useHostStore((s) => s.turnStartedAt[agentId]);
  const pending = useHostStore((s) => Object.keys(s.pendingToolUse[agentId] ?? {}).length);
  const git = useHostStore((s) => s.gitStates[agentId]);
  const pr = useHostStore((s) => s.prStates[agentId]);
  const tasks = useHostStore((s) => s.backgroundTasks[agentId]);
  const elapsed = useElapsed(startedAt, !!agent && isBusy(agent));
  if (!agent) return null;
  if (pending > 0) {
    return (
      <>
        <span className="dot waiting" style={{ width: 6, height: 6 }} />
        Needs approval
      </>
    );
  }
  if (agent.status === "spawning" || agent.status === "running") {
    return (
      <>
        <span className={`dot ${agent.status}`} style={{ width: 6, height: 6 }} />
        {STATUS_LABEL[agent.status]}
        {startedAt ? ` · ${fmtElapsed(elapsed)}` : ""}
      </>
    );
  }
  if (needsSignIn(agent)) {
    return (
      <>
        <span className="dot waiting" style={{ width: 6, height: 6 }} />
        {SIGN_IN_TO_CONTINUE}
      </>
    );
  }
  if (agent.status === "error") {
    return (
      <>
        <span className="dot error" style={{ width: 6, height: 6 }} />
        Paused · error
      </>
    );
  }
  // The turn is over but its sub-agents are not: the header keeps saying so
  // rather than dropping to the diff line.
  const subagents = subagentCounts(tasks, Date.now());
  if (subagents.running > 0) {
    return (
      <>
        <span className="dot running" style={{ width: 6, height: 6 }} />
        {subagentLabel(subagents.running)} working
      </>
    );
  }
  // A planning chat has no checkout to report on: nothing loads its git state
  // (see `loadAgent`), so the diff line below would read "clean" forever.
  if (agent.purpose) return <>Planning chat</>;
  const changed = (git?.additions ?? 0) + (git?.deletions ?? 0) > 0;
  return (
    <>
      {changed && (
        <>
          <span className="add">+{git?.additions}</span>
          <span className="rem">−{git?.deletions}</span>
          <span>·</span>
        </>
      )}
      {/* Unread is not clean: nothing is claimed until a read lands. */}
      {!git ? "…" : git.unpushed ? `${git.unpushed} unpushed` : "clean"}
      {pr ? ` · PR #${pr.number}` : ""}
    </>
  );
}

/** `tab` is the one to open on — a nav prop, so a push tap about the PR can land
 *  on Ship; anything unrecognized, or nothing, opens the chat. */
export function AgentScreen({ agentId, tab: initialTab }: { agentId: string; tab?: string }) {
  const agent = useHostStore((s) => agentOf(s, agentId));
  const project = useHostStore((s) => projectOf(s, agentId));
  const pop = useApp((s) => s.pop);
  const { openSheet } = useHostNav();
  const git = useHostStore((s) => s.gitStates[agentId]);
  const ensureAgent = useHostStore((s) => s.ensureAgent);
  const connected = useHostStore((s) => s.connection === "connected");
  const [tab, setTab] = useState<Tab>(isTab(initialTab) ? initialTab : "chat");
  const [dir, setDir] = useState(1);
  // Owned here so sending a message can re-pin the log to the bottom.
  const pinnedToBottom = useRef(true);

  // An id with no record behind it: a notification tapped on a cold launch, or
  // a deep link, opens this screen before anything has listed the agent — and a
  // planning chat is never in the snapshot at all. Fetching it by id is what
  // turns the blank screen into the chat the tap named.
  const missing = agent === undefined;
  useEffect(() => {
    if (missing && connected) void ensureAgent(agentId);
  }, [missing, connected, agentId, ensureAgent]);

  // A purpose-tagged workspace is a conversation, not a piece of work: the PM
  // never edits a file and the host denies it the publish ops, so Changes and
  // Ship have nothing to show and the tab bar has nothing to choose between.
  const planning = !!agent?.purpose;
  const pane = planning ? "chat" : tab;
  useGitFollow(agentId, pane);

  if (!agent) return null;

  const go = (next: string) => {
    setDir(TABS.indexOf(next as Tab) > TABS.indexOf(tab) ? 1 : -1);
    setTab(next as Tab);
  };

  return (
    <>
      <Nav
        onBack={pop}
        backLabel={project?.name ?? "Back"}
        // Title over codename, as the desktop header has it: what the agent is
        // doing leads, the codename prefixes the status line.
        title={
          <>
            <span className="tx">{agentTitle(agent)}</span>
            <ProviderMark id={agent.provider} />
          </>
        }
        sub={
          <>
            <span className="tx">{agent.name}</span>
            <span>·</span>
            <Subtitle agentId={agentId} />
          </>
        }
        right={
          <button
            type="button"
            className="ibtn"
            onClick={() => openSheet("agentMore", { agentId })}
            aria-label="More"
          >
            <Icon name="more" size={20} />
          </button>
        }
      />
      {!planning && (
        <div className="ag-tabs">
          <Segmented
            items={[
              { id: "chat", label: "Chat" },
              { id: "changes", label: "Changes", count: git?.files.length ?? 0 },
              { id: "ship", label: "Ship" },
            ]}
            value={tab}
            onChange={go}
          />
        </div>
      )}
      <div className="ag-body">
        {agent.status === "spawning" ? (
          <SpawnPane task={agent.task} base={baseOf(agent)} branch={branchOf(agent)} />
        ) : (
          <div
            key={pane}
            className="pane"
            style={
              {
                "--dir": `${dir * 14}px`,
                display: "flex",
                flexDirection: "column",
                flex: 1,
                minHeight: 0,
              } as React.CSSProperties
            }
          >
            {pane === "chat" && <ChatTab agent={agent} pinRef={pinnedToBottom} />}
            {pane === "changes" && <ChangesTab agent={agent} onDelegated={() => go("chat")} />}
            {pane === "ship" && (
              <ShipTab
                agent={agent}
                onDelegated={() => go("chat")}
                onShowChanges={() => go("changes")}
              />
            )}
          </div>
        )}
      </div>
      {pane === "chat" && agent.status !== "spawning" && (
        <Composer
          agent={agent}
          onSend={() => {
            pinnedToBottom.current = true;
          }}
        />
      )}
    </>
  );
}
