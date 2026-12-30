import { useCallback } from "react";
import { useAppStore, useHostId } from "@/store";
import { gitScopeKey, splitCheckoutKey } from "@/store/git";

/** What the panel shows while the file editor's last write is still on its
 *  way to disk. */
const SAVING = "Saving your edits…";

/** Two short-lived UI signals the panel shows for actions that otherwise
 *  leave no visible trace:
 *  - `busy`: the in-flight async verb (dimmed body, spinner, busy CTA). A
 *    write of the file editor counts too: until it lands, an action here
 *    would run on a tree that is about to change,
 *  - `notice`: a transient confirmation toast (push/pull/rebase, delegation).
 *  Both live in the store, keyed by environment and checkout: an action
 *  outlives the section that started it (the section mounts per checkout),
 *  so the lock and its outcome have to as well, or coming back to the
 *  checkout mid-push would offer the push again. The key is taken here, when
 *  the action starts, and travels with it — a push begun on one host posts
 *  its outcome to that host however the user moves meanwhile. */
export function useTransientFeedback(checkout: string) {
  const envId = useHostId();
  const scoped = gitScopeKey(envId, checkout);
  const saves = gitScopeKey(envId, splitCheckoutKey(checkout).agentId);
  const busy = useAppStore(
    (s) => s.gitBusy[scoped] ?? ((s.editorSaves[saves] ?? 0) > 0 ? SAVING : null),
  );
  const notice = useAppStore((s) => s.gitNotices[scoped] ?? null);
  const runGitBusy = useAppStore((s) => s.runGitBusy);
  const noteGitAction = useAppStore((s) => s.noteGitAction);
  const runBusy = useCallback(
    (label: string, fn: () => Promise<unknown>) => runGitBusy(scoped, label, fn),
    [scoped, runGitBusy],
  );
  const showNotice = useCallback(
    (text: string) => noteGitAction(scoped, text),
    [scoped, noteGitAction],
  );
  return { busy, runBusy, notice, showNotice };
}
