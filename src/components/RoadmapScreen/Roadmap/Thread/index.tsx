import { useEffect, useRef, useState } from "react";
import { AgentIdentityChip } from "@/components/AgentIdentityChip";
import { Icon } from "@/components/Icon";
import { IconButton } from "@/components/ui/IconButton";
import { Loader } from "@/components/ui/Loader";
import { DEFAULT_PROVIDER_ID } from "@/data/providers";
import type { RoadmapState } from "../useRoadmap";
import { ChatPane } from "./ChatPane";
import { ChatPicker } from "./ChatPicker";
import { NewChatScreen } from "./NewChatScreen";
import { useAgentOptions } from "./NewChatScreen/options";
import { type ChatAgentPick, usePmChats } from "./usePmChats";

/** The left column: a real conversation with the project's PM agent.
 *
 *  Each chat is its own workspace, so the agent can read the codebase it
 *  reasons about — and each is deliberately disposable: start a new one
 *  whenever the subject changes rather than letting a single thread grow until
 *  its context is worthless. The agent cannot edit or publish code (the backend
 *  denies it the publish ops); the only thing it can put on the board is a
 *  proposal the user accepts. */
export function Thread({
  roadmap,
  repoPath,
  chatRequest,
  onChatRequestTaken,
  onUserTurn,
}: {
  roadmap: RoadmapState;
  repoPath: string;
  /** An opening turn the board asked for ("Open in PM chat" on an inbox card):
   *  start a new chat with it as soon as the list has loaded. */
  chatRequest?: string | null;
  onChatRequestTaken?: () => void;
  /** The user spoke in this column: started a chat, or sent a message in one. */
  onUserTurn?: () => void;
}) {
  const { projectId } = roadmap;
  const chats = usePmChats(projectId, repoPath);
  const { selected } = chats;
  // The pick the new-chat screen would open on: the PM preset, else the default
  // provider.
  const { custom } = useAgentOptions(chats.defaultAgentId);
  const defaultPick: ChatAgentPick = custom[0]?.pick ?? { provider: DEFAULT_PROVIDER_ID };
  /** The user asked for the new-chat screen. With no chats yet that screen is
   *  the column's only body anyway — see `newChat` below — so this flag is only
   *  what makes it *replace* a conversation. */
  const [composing, setComposing] = useState(false);

  // The screen stays up for the whole spawn — it shows its own "starting" state,
  // and closing it first would flash the *previous* conversation back on screen
  // for as long as the spawn takes. A failed spawn leaves it up with the error.
  const start = async (pick: ChatAgentPick, firstMessage?: string) => {
    if (!(await chats.startChat(pick, firstMessage))) return;
    setComposing(false);
    onUserTurn?.();
  };

  // Taken before the spawn, so a re-render mid-spawn can't start it twice. Read
  // through a ref: the pick and the callbacks re-identify every render, and only
  // the request itself (and the list being ready) means "start one now".
  const takeRequest = useRef((_message: string) => {});
  takeRequest.current = (message) => {
    onChatRequestTaken?.();
    void start(defaultPick, message);
  };
  useEffect(() => {
    if (!chatRequest || chats.loading || !projectId) return;
    takeRequest.current(chatRequest);
  }, [chatRequest, chats.loading, projectId]);

  // The new-chat screen owns the body whenever the user asked for it, and
  // whenever there is no conversation to show instead.
  const newChat = !chats.loading && !!projectId && (composing || !selected);

  return (
    <section className="rm-thread">
      <div className="rm-thread-head flex-center">
        {/* A live chat wears its agent's identity; the session screen and the
            empty column wear the same planning mark the screen leads with, so
            the header and the body below it read as one thing. */}
        {selected && !newChat ? (
          <AgentIdentityChip agent={selected} size={20} />
        ) : (
          <span className="rm-pm-badge iflex-center">
            <Icon name="notebookPen" size={12} />
          </span>
        )}

        {newChat ? (
          <span className="rm-pm-n text-sm">New planning session</span>
        ) : selected ? (
          <ChatPicker
            chats={chats.chats}
            selected={selected}
            onSelect={chats.select}
            onNew={() => setComposing(true)}
            onDelete={(id) => void chats.deleteChat(id)}
          />
        ) : (
          <span className="rm-pm-n text-sm">Project manager</span>
        )}

        <span className="grow" />

        {/* One affordance, two directions: open the screen, or leave it for the
            chat you came from. Absent while the screen is the only body there
            is — the project's first chat has nothing to go back to. */}
        {selected &&
          (newChat ? (
            <IconButton
              tip="Back to the chat"
              aria-label="Back to the chat"
              onClick={() => setComposing(false)}
            >
              <Icon name="close" />
            </IconButton>
          ) : (
            <IconButton
              tip="New planning session"
              aria-label="New planning session"
              onClick={() => setComposing(true)}
            >
              <Icon name="plus" />
            </IconButton>
          ))}
      </div>

      {chats.error && (
        <div className="rm-thread-err flex-center text-xs">
          <span className="rm-thread-err-t">{chats.error}</span>
          <button type="button" className="rm-thread-err-x" onClick={chats.clearError}>
            Dismiss
          </button>
        </div>
      )}

      {chats.loading ? (
        <div className="rm-thread-state iflex-center text-sm">
          <Loader variant="inherit" /> Loading…
        </div>
      ) : !projectId ? (
        <div className="rm-thread-state text-sm">
          This repo isn’t part of a project yet, so it has no project manager to talk to.
        </div>
      ) : newChat ? (
        <NewChatScreen
          defaultAgentId={chats.defaultAgentId}
          starting={chats.starting}
          // An empty board's first session is the project's start: ask for the idea.
          placeholder={roadmap.blank ? "Describe what you want to build…" : undefined}
          onStart={(pick, firstMessage) => void start(pick, firstMessage)}
          onCancel={selected ? () => setComposing(false) : undefined}
        />
      ) : selected ? (
        <ChatPane
          key={selected.id}
          agent={selected}
          codes={roadmap.codes}
          onCodeClick={roadmap.focusItem}
          onSent={onUserTurn}
        />
      ) : null}
    </section>
  );
}
