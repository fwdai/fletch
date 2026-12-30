// The agent's git state as one answer across every checkout it has, from the
// store's git poll (`store/gitSync` keeps the focused agent's checkouts a
// second fresh while the right rail shows). The Code panel is about the
// agent's work as a whole, so nothing in it may read the primary checkout
// alone: a secondary repo's commits are changes too, and a checkout the host
// refuses to read is not a clean one.
import { useMemo } from "react";
import { useShallow } from "zustand/react/shallow";
import type { AgentRecord, FileStatus, GitState } from "@/api";
import { useAppStore } from "@/store";
import { checkoutKey } from "@/store/git";
import { fileRevision } from "@/util/diff";

/** One checkout of the agent as the store knows it. Neither field until its
 *  poll has answered; `blocked` when the host refuses to run git there. */
export interface CheckoutGit {
  subdir: string;
  state?: GitState;
  /** Config keys the host refuses to run git over (`git::hardening`). */
  blocked?: string[];
}

export interface AgentGit {
  /** Every checkout has answered, with a state or a refusal. Until then the
   *  rest is unknown, not empty. */
  answered: boolean;
  /** Uncommitted files across the checkouts, each path prefixed with its
   *  checkout's directory for a multi-repo agent (as `list_changed_files`
   *  prefixes them); null until `answered`. */
  files: FileStatus[] | null;
  /** Commits ahead of the base, over every checkout. */
  ahead: number;
  /** The checkouts (their `subdir`s) whose git state the host can't read:
   *  whatever is in them is unknown, and nothing here speaks for them. */
  blocked: string[];
}

export function aggregateGit(checkouts: CheckoutGit[]): AgentGit {
  const answered = checkouts.every((c) => c.state !== undefined || c.blocked !== undefined);
  // The store keeps a checkout's last good state when the host starts
  // refusing it; that state is history, not the tree now, so a blocked
  // checkout contributes nothing but its name.
  const readable = (c: CheckoutGit) => (c.blocked === undefined ? c.state : undefined);
  const multi = checkouts.length > 1;
  const files = !answered
    ? null
    : multi
      ? checkouts.flatMap((c) =>
          (readable(c)?.files ?? []).map((f) => ({ ...f, path: `${c.subdir}/${f.path}` })),
        )
      : (readable(checkouts[0])?.files ?? []);
  return {
    answered,
    files,
    ahead: checkouts.reduce((n, c) => n + (readable(c)?.ahead ?? 0), 0),
    blocked: checkouts.filter((c) => c.blocked !== undefined).map((c) => c.subdir),
  };
}

export function useAgentGit(agent: AgentRecord): AgentGit {
  // The selectors hand back the store's own per-checkout values, which are the
  // same references from one call to the next; the checkouts are assembled in
  // the memo. A selector that built them would never return an equal result.
  const keys = agent.repos.map((repo, i) =>
    checkoutKey(agent.id, i === 0 ? undefined : repo.subdir),
  );
  const states = useAppStore(useShallow((s) => keys.map((k) => s.gitStates[k])));
  const blocked = useAppStore(useShallow((s) => keys.map((k) => s.gitBlocked[k])));
  return useMemo(
    () =>
      aggregateGit(
        agent.repos.map((repo, i) => ({
          subdir: repo.subdir,
          state: states[i],
          blocked: blocked[i],
        })),
      ),
    [agent.repos, states, blocked],
  );
}

/** The agent's checkouts as the store holds them, for a selector to read. */
function checkoutsIn(
  s: { gitStates: Record<string, GitState>; gitBlocked: Record<string, string[]> },
  agent: AgentRecord,
): CheckoutGit[] {
  return agent.repos.map((repo, i) => {
    const key = checkoutKey(agent.id, i === 0 ? undefined : repo.subdir);
    return { subdir: repo.subdir, state: s.gitStates[key], blocked: s.gitBlocked[key] };
  });
}

/** How many files have uncommitted changes across the checkouts — the length
 *  of `aggregateGit`'s list without building it; null until every checkout
 *  has answered. */
export function countChanged(checkouts: CheckoutGit[]): number | null {
  if (!checkouts.every((c) => c.state !== undefined || c.blocked !== undefined)) return null;
  return checkouts.reduce(
    (n, c) => n + (c.blocked === undefined ? (c.state?.files.length ?? 0) : 0),
    0,
  );
}

/** How many files the agent has uncommitted changes in, across its checkouts:
 *  the number the Code tab and its Changes switch both show. Before the first
 *  full read answers it is the fleet poll's count, which covers the primary
 *  checkout alone. A number straight from the selector, so a poll that
 *  changes nothing re-renders nobody. */
export function useChangedCount(agent: AgentRecord): number {
  return useAppStore(
    (s) => countChanged(checkoutsIn(s, agent)) ?? s.gitShortstats[agent.id]?.file_count ?? 0,
  );
}

/** One checkout's part of `treeSignal`: where its HEAD is, and how `path`
 *  (relative to this checkout, or null when the file is another's) stands. */
function checkoutSignal(c: CheckoutGit, path: string | null): string {
  const g = c.blocked === undefined ? c.state : undefined;
  if (!g) return "";
  const entry = path == null ? undefined : g.files.find((f) => f.path === path);
  const file = entry ? `${entry.kind}:${fileRevision(entry)}` : "";
  return `${g.head_sha ?? ""}@${g.branch}+${g.ahead}-${g.behind}|${file}`;
}

/** A value that moves whenever `path` may read differently on disk: one of the
 *  checkouts moved (another commit, another branch), or the file's own status
 *  or revision did. `path` is as the Code panel addresses it — prefixed with
 *  its checkout's directory for a multi-repo agent. */
export function treeSignal(checkouts: CheckoutGit[], path: string): string {
  const multi = checkouts.length > 1;
  return checkouts
    .map((c) => {
      const own = !multi
        ? path
        : path.startsWith(`${c.subdir}/`)
          ? path.slice(c.subdir.length + 1)
          : null;
      return checkoutSignal(c, own);
    })
    .join(",");
}

/** `treeSignal` for `path`, from the store. An editor over the file reads it
 *  again when this changes; a string straight from the selector, so the
 *  editor renders only when it does. */
export function useTreeSignal(agent: AgentRecord, path: string): string {
  return useAppStore((s) => treeSignal(checkoutsIn(s, agent), path));
}
