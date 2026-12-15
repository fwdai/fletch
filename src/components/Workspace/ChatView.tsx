import { type MutableRefObject, useRef } from "react";
import type { AgentRecord } from "@/api";
import { useAppStore } from "@/store";
import { endedOnAccountError } from "./AccountPicker/accountError";
import { SwitchAccountHint } from "./AccountPicker/SwitchAccountHint";
import { ChatComposer } from "./ChatComposer";
import { ChatSearch } from "./ChatSearch";
import { type FindInChat, useFindInChat } from "./ChatSearch/useFindInChat";
import { CodeUndoBar } from "./CodeUndoBar";
import { TranscriptList } from "./messages/TranscriptList";
import { isTurnPending } from "./messages/turnPending";
import { type Transcript, useTranscript } from "./messages/useTranscript";
import { useLiveBusy } from "./useLiveBusy";

/** The conversation pane: scrolling chat log + composer at the bottom.
 *  The composer here dispatches the user's message via the store; it
 *  doesn't care about provider routing yet. The log (ChatLog) and the
 *  composer under it (ChatFoot) also stand apart, for the work page, which
 *  keeps the log behind a door and the composer at its foot. */
export function ChatView({ agent }: { agent: AgentRecord }) {
  // Sending a message takes the log back to its bottom.
  const toBottom = useRef(() => {});
  const find = useFindInChat(agent.id);

  // Log derivation (lazy history load, display policy, tool pairing, per-turn
  // bookkeeping) lives in useTranscript, shared with the other chat surfaces.
  const transcript = useTranscript(agent);

  // "Is working" (see useLiveBusy), shared with the Roadmap tab's PM chat and
  // the sidebar's own derivation so every surface settles on the same beat.
  const liveBusy = useLiveBusy(agent, transcript.awaitingInput);

  return (
    <div className="chat">
      <ChatLog
        agent={agent}
        transcript={transcript}
        liveBusy={liveBusy}
        find={find}
        toBottomRef={toBottom}
      />
      <ChatFoot
        agent={agent}
        transcript={transcript}
        liveBusy={liveBusy}
        onSend={() => toBottom.current()}
      />
    </div>
  );
}

/** The scrolling log with find-in-conversation over it. Sits in a positioned
 *  box (`.chat`), which the find bar floats in. */
export function ChatLog({
  agent,
  transcript,
  liveBusy,
  find,
  toBottomRef,
}: {
  agent: AgentRecord;
  transcript: Transcript;
  liveBusy: boolean;
  find: FindInChat;
  toBottomRef?: MutableRefObject<() => void>;
}) {
  const scrollRef = useRef<HTMLDivElement | null>(null);
  const { items, turns } = transcript;

  // Phase A: user just sent a turn-starting prompt and nothing has landed yet.
  // A quiet inline anchor (dots only — label lives in the bottom status strip).
  // Only on the first turn: for later turns the chat already has content above
  // and the bottom status strip carries the "is working" signal, so the inline
  // anchor is redundant.
  const turnPending = liveBusy && isTurnPending(items) && turns.length <= 1;

  return (
    <>
      {find.open && (
        <ChatSearch
          containerRef={scrollRef}
          query={find.query}
          onQueryChange={find.setQuery}
          contentVersion={items}
          onClose={find.close}
        />
      )}
      <TranscriptList
        agent={agent}
        transcript={transcript}
        liveBusy={liveBusy}
        pending={turnPending}
        scrollRef={scrollRef}
        toBottomRef={toBottomRef}
        hideNav={find.open}
        revealQuery={find.open ? find.query : ""}
      />
    </>
  );
}

/** Live-timer anchor: when the host's open turn began (`turnStartedAt`, the
 *  same value the footer's duration uses, so they never drift). A host from
 *  before open turns has none to say until the agent runs, and none on a
 *  reload mid-turn: there the open turn's persisted start stands in, and
 *  until either the strip shows without a count. */
export function useLiveStartedAt(
  agentId: string,
  transcript: Transcript,
  liveBusy: boolean,
): number | undefined {
  const turnStartedAt = useAppStore((s) => s.turnStartedAt[agentId]);
  return liveBusy ? (turnStartedAt ?? transcript.openTurnStartedAt) : undefined;
}

/** What docks under a log: the undo bar for the code a rewind restored, the
 *  account hint after a turn that failed on its account, and the composer. */
export function ChatFoot({
  agent,
  transcript,
  liveBusy,
  placeholder,
  onSend,
}: {
  agent: AgentRecord;
  transcript: Transcript;
  liveBusy: boolean;
  /** The composer's prompt while it can send; its own default otherwise. */
  placeholder?: string;
  onSend?: () => void;
}) {
  const liveStartedAt = useLiveStartedAt(agent.id, transcript, liveBusy);
  return (
    <>
      <CodeUndoBar agentId={agent.id} />
      {!liveBusy && endedOnAccountError(transcript.items) && <SwitchAccountHint agent={agent} />}
      <ChatComposer
        agent={agent}
        activeModel={transcript.activeModel}
        liveBusy={liveBusy}
        liveStartedAt={liveStartedAt}
        placeholder={placeholder}
        onSend={onSend}
      />
    </>
  );
}
