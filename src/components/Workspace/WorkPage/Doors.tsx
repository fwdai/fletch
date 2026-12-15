import { type MutableRefObject, useEffect, useRef, useState } from "react";
import type { AgentRecord, RoadmapItem } from "@/api";
import { useTour } from "@/components/RightPanel/Code/Changes/Walkthrough/useWalkthrough";
import { presetReviewAllChanges } from "@/components/RightPanel/Code/prefs";
import { TicketBrief } from "@/components/RoadmapChip/TicketBrief";
import type { FindInChat } from "@/components/Workspace/ChatSearch/useFindInChat";
import { ChatLog } from "@/components/Workspace/ChatView";
import { DiffCount } from "@/components/Workspace/messages/presenters/util";
import type { Transcript } from "@/components/Workspace/messages/useTranscript";
import { fmtDur } from "@/components/Workspace/RunTimer";
import { useAppStore } from "@/store";
import { plural } from "@/util/format";
import { Door } from "./Door";
import { changesOf } from "./select";
import type { Landing } from "./useLanding";
import { useOpenRightTab } from "./useOpenRightTab";

/** Everything behind the work, a line each, only the ones that apply: the
 *  item's acceptance criteria and the conversation open in place; the
 *  changes open the Code tab, the checks and the review the Git tab. */
export function Doors({
  agent,
  item,
  landing,
  transcript,
  liveBusy,
  talk,
  find,
  toBottomRef,
}: {
  agent: AgentRecord;
  item: RoadmapItem | null;
  landing: Landing;
  transcript: Transcript;
  liveBusy: boolean;
  /** The conversation's door, held by the page so ⌘F can open it. */
  talk: { open: boolean; setOpen: (open: boolean) => void };
  find: FindInChat;
  toBottomRef: MutableRefObject<() => void>;
}) {
  const [acceptOpen, setAcceptOpen] = useState(false);
  const openTab = useOpenRightTab(agent.id);
  const codeTab = useAppStore((s) => s.features.code);
  const gitTab = useAppStore((s) => s.features.git);
  const git = useAppStore((s) => s.gitStates[agent.id] ?? null);
  const stats = useAppStore((s) => s.gitShortstats[agent.id] ?? null);
  const tour = useTour(agent.id);

  const row = (key: string) => landing.rows.find((r) => r.key === key);
  const commits = row("commits");
  const checks = row("checks");
  const review = row("review");
  const tree = changesOf(git, stats);
  const steps = tour?.steps.length ?? 0;
  const openGit = gitTab ? () => openTab("git") : undefined;
  // Every change since the fork, the way the Git panel's "Review all changes
  // in Code" opens it.
  const openChanges = codeTab
    ? () => {
        presetReviewAllChanges();
        openTab("code");
      }
    : openGit;

  const { turns, turnFooters, items } = transcript;
  const ran = turnFooters.reduce((sum, f) => sum + (f?.runSec ?? 0), 0);
  const talkSummary = [
    turns.length > 0 ? plural(turns.length, "turn") : null,
    ran > 0 ? fmtDur(ran) : null,
    liveBusy ? "live" : null,
  ]
    .filter(Boolean)
    .join(" · ");

  // Opened, the conversation comes up under its line.
  const talkRef = useRef<HTMLDivElement>(null);
  useEffect(() => {
    if (talk.open) talkRef.current?.scrollIntoView?.({ block: "start", behavior: "smooth" });
  }, [talk.open]);

  return (
    <div className="wp-doors">
      {item && item.accept.length > 0 && (
        <Door
          icon="task"
          name="Acceptance"
          summary={plural(item.accept.length, "criterion", "criteria")}
          open={acceptOpen}
          onClick={() => setAcceptOpen(!acceptOpen)}
        >
          <div className="wp-door-body">
            <TicketBrief accept={item.accept} />
          </div>
        </Door>
      )}
      {(tree || (commits && commits.mark !== "idle")) && (
        <Door
          icon="code"
          name="Changes"
          summary={
            <>
              {tree ? (
                <>
                  {plural(tree.files, "file")}{" "}
                  <DiffCount additions={tree.additions} deletions={tree.deletions} /> · uncommitted
                </>
              ) : (
                commits?.summary
              )}
              {steps > 0 && ` · walkthrough in ${plural(steps, "step")}`}
            </>
          }
          onClick={openChanges}
        />
      )}
      {checks && (
        <Door
          icon="checkCircle"
          name="Checks"
          summary={checks.summary}
          tone={checks}
          onClick={openGit}
        />
      )}
      {review && (
        <Door
          icon="search"
          name="Review"
          summary={review.summary}
          tone={review}
          onClick={openGit}
        />
      )}
      {items.length > 0 && (
        <div ref={talkRef}>
          <Door
            icon="feedback"
            name="Conversation"
            summary={talkSummary}
            open={talk.open}
            onClick={() => {
              if (talk.open) find.close();
              talk.setOpen(!talk.open);
            }}
          >
            <div className="wp-talk chat">
              <ChatLog
                agent={agent}
                transcript={transcript}
                liveBusy={liveBusy}
                find={find}
                toBottomRef={toBottomRef}
              />
            </div>
          </Door>
        </div>
      )}
    </div>
  );
}
