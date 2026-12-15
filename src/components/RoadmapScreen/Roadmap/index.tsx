import { useRef, useState } from "react";
import type { RoadmapItem } from "@/api";
import { ROADMAP_MIN_BOARD, ROADMAP_MIN_THREAD } from "@/storage/preferences";
import { useAppStore } from "@/store";
import { useSplitter } from "@/util/splitter";
import { Board } from "./Board";
import { inboxChatPrompt } from "./inbox";
import { Thread } from "./Thread";
import { threadPanel } from "./threadPanel";
import type { RoadmapState } from "./useRoadmap";

export type { RoadmapState } from "./useRoadmap";
export { useRoadmap } from "./useRoadmap";

/** The Roadmap tab of the project page: the board, and — opened from the
 *  board's header ("Plan with PM"), and always on an empty board, where the PM
 *  is how a project starts — a real chat with the project's PM agent beside it.
 *
 *  With the thread open the columns split the page evenly and are resizable
 *  from the rule between them; the drag reuses the app shell's splitter, and
 *  the width is persisted on drag end. Closed, the board takes the page.
 *
 *  Board state is owned by `useRoadmap` in the parent, because the page header
 *  shows the same counts the board does. The chats are owned by the Thread —
 *  nothing above it needs them. */
export function Roadmap({ roadmap, repoPath }: { roadmap: RoadmapState; repoPath: string }) {
  const preferred = useAppStore((s) => s.roadmapThreadOpen);
  const toggleThread = useAppStore((s) => s.toggleRoadmapThread);
  // Computed once here and handed to the board, whose header switch shows it.
  const thread = threadPanel(preferred, roadmap);
  // An inbox card's "Open in PM chat": the opening turn for a new planning
  // chat, handed to the thread (opened if it was closed), which starts it.
  const [chatRequest, setChatRequest] = useState<string | null>(null);
  const openInChat = (item: RoadmapItem) => {
    setChatRequest(inboxChatPrompt(item));
    if (!thread.open) toggleThread();
  };
  const width = useAppStore((s) => s.roadmapBoardWidth);
  const setWidth = useAppStore((s) => s.setRoadmapBoardWidth);
  const commitWidth = useAppStore((s) => s.commitRoadmapBoardWidth);
  const board = useRef<HTMLElement>(null);

  const onDrag = useSplitter(
    // Measured off the element rather than read from `width`: until the first
    // drag the board is sized by CSS (50%) and the store holds null, so there
    // is no number to start the drag from.
    () => board.current?.getBoundingClientRect().width ?? 0,
    setWidth,
    "right",
    commitWidth,
    {
      min: ROADMAP_MIN_BOARD,
      // The board may take everything the chat doesn't need. Measured from the
      // splitter's parent — this row — whose width is fixed for the drag.
      max: (el) => (el.parentElement?.getBoundingClientRect().width ?? 0) - ROADMAP_MIN_THREAD,
    },
  );

  return (
    <div className="rm">
      {thread.open && (
        <>
          <Thread
            roadmap={roadmap}
            repoPath={repoPath}
            chatRequest={chatRequest}
            onChatRequestTaken={() => setChatRequest(null)}
            // The user speaking to the PM while only the empty board holds the
            // thread open makes open the preference: the board is about to
            // hold the PM's first proposal, and the conversation must not
            // close under it.
            onUserTurn={() => {
              if (!preferred) toggleThread();
            }}
          />
          <div className="splitter" onMouseDown={onDrag} />
        </>
      )}
      <Board
        roadmap={roadmap}
        repoPath={repoPath}
        thread={thread}
        width={thread.open ? width : null}
        asideRef={board}
        onOpenInChat={openInChat}
      />
    </div>
  );
}
