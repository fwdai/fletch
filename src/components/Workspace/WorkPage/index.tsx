// The work page: a workspace as one piece of work rather than a chat. What was
// asked, where it stands, the one decision that is the user's, what the agent
// concluded, and a line for each thing behind it — the acceptance criteria,
// the changes, the checks, the review, the conversation — that opens where it
// lives. The composer stays at the foot, so a follow-up is always one line
// away; the conversation itself is behind its door, in full.

import { type ReactNode, useEffect, useRef, useState } from "react";
import type { AgentRecord, RoadmapItem } from "@/api";
import { buildingAgent } from "@/components/RoadmapScreen/Roadmap/builders";
import { useAppStore } from "@/store";
import { useWorkState } from "@/workState";
import { useFindInChat } from "../ChatSearch/useFindInChat";
import { ChatFoot, useLiveStartedAt } from "../ChatView";
import { useTranscript } from "../messages/useTranscript";
import { useLiveBusy } from "../useLiveBusy";
import { WorkspaceHeader } from "../WorkspaceHeader";
import { DecisionCard } from "./DecisionCard";
import { Doors } from "./Doors";
import { Outcome } from "./Outcome";
import { outcomeOf, pendingQuestion } from "./select";
import { Title } from "./Title";
import { useLanding } from "./useLanding";
import { useOpenRightTab } from "./useOpenRightTab";

export function WorkPage({
  agent,
  item,
  banners,
}: {
  agent: AgentRecord;
  /** The roadmap item the agent is working, resolved once for the pane. */
  item: RoadmapItem | null;
  /** The workspace's crash and sync notices, under the header as anywhere. */
  banners: ReactNode;
}) {
  // The queue building the item with this agent is the one input of the work
  // state the store does not hold.
  const building = item != null && buildingAgent(item) === agent.id;
  const state = useWorkState(agent, building);
  const landing = useLanding(agent);
  const transcript = useTranscript(agent);
  const liveBusy = useLiveBusy(agent, transcript.awaitingInput);
  const startedAt = useLiveStartedAt(agent.id, transcript, liveBusy);
  const openTab = useOpenRightTab(agent.id);
  const gitTab = useAppStore((s) => s.features.git);

  // The conversation's door: ⌘F opens it with the find bar over it.
  const [talkOpen, setTalkOpen] = useState(false);
  const find = useFindInChat(agent.id, () => setTalkOpen(true));
  // A request to show one of this conversation's rows (stepping back out of
  // a sub-agent thread lands on its card) opens the door: the row that
  // answers it is only mounted with the conversation.
  const focusHere = useAppStore((s) => s.chatFocus?.agentId === agent.id);
  useEffect(() => {
    if (focusHere) setTalkOpen(true);
  }, [focusHere]);
  // A send takes the conversation, when it is open, back to its bottom.
  const toBottom = useRef(() => {});

  const { items, openTurnStart, awaitingInput } = transcript;
  const question = pendingQuestion(items, openTurnStart);
  const placeholder = liveBusy
    ? "Steer it, or queue a follow-up…"
    : question
      ? undefined
      : "Ask for a change…";

  return (
    <div className="pane center fade-in work-page">
      <WorkspaceHeader agent={agent} item={item} state={state} compactChip />
      {banners}
      <div className="wp-scroll">
        <div className="wp-col">
          <Title agent={agent} item={item} />
          <DecisionCard
            agentId={agent.id}
            state={state}
            landing={landing}
            question={question}
            live={liveBusy ? { items, startedAt } : null}
            onOpenGit={gitTab ? () => openTab("git") : null}
          />
          <Outcome text={outcomeOf(items, liveBusy || awaitingInput)} />
          <Doors
            agent={agent}
            item={item}
            landing={landing}
            transcript={transcript}
            liveBusy={liveBusy}
            talk={{ open: talkOpen, setOpen: setTalkOpen }}
            find={find}
            toBottomRef={toBottom}
          />
        </div>
      </div>
      <ChatFoot
        agent={agent}
        transcript={transcript}
        liveBusy={liveBusy}
        placeholder={placeholder}
        onSend={() => toBottom.current()}
      />
    </div>
  );
}
