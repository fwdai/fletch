import { describe, expect, it } from "vitest";
import type { GitState, PrChecks, PrComment, PrState, ReviewState } from "@/api";
import { buildFooter, type FooterInput, focusFooter } from "./footerModel";

function git(over: Partial<GitState> = {}): GitState {
  return {
    branch: "feat",
    parent_branch: "main",
    ahead: 0,
    behind: 0,
    unpushed: 0,
    files: [],
    additions: 0,
    deletions: 0,
    has_origin: true,
    ...over,
  };
}
const file = (kind: GitState["files"][number]["kind"] = "modified") => ({
  path: "a.ts",
  kind,
  staged: false,
  additions: 1,
  deletions: 0,
});
function pr(over: Partial<PrState> = {}): PrState {
  return {
    number: 7,
    url: "https://x",
    state: "open",
    title: "t",
    mergeable: "mergeable",
    ...over,
  };
}
function checks(over: Partial<PrChecks> = {}): PrChecks {
  return {
    merge_state: "clean",
    rollup: "passing",
    total: 1,
    passed: 1,
    failed: 0,
    pending: 0,
    required_failing: [],
    runs: [],
    ...over,
  };
}
const thread = (we_replied_last: boolean) =>
  ({ url: "u", author: "a", is_bot: true, body: "b", replies: 0, we_replied_last }) as PrComment;

function footer(over: Partial<FooterInput>) {
  return buildFooter({
    git: git(),
    pr: null,
    checks: null,
    mergeState: null,
    comments: null,
    base: "main",
    commitMode: "agent-commit-pr",
    customActive: false,
    githubConnected: true,
    hasOrigin: true,
    ...over,
  });
}
const keys = (f: ReturnType<typeof buildFooter>) =>
  f.groups.flatMap((g) => g.items.map((i) => i.key));
const group = (f: ReturnType<typeof buildFooter>, title: string | undefined) =>
  f.groups.find((g) => g.title === title);

describe("buildFooter · primary follows the ladder", () => {
  it("loads before the first git read, with no menu to run blind", () => {
    const f = footer({ git: null });
    expect(f.primary.key).toBe("loading");
    expect(f.groups).toEqual([]);
  });

  it("commits uncommitted work in the sticky mode", () => {
    expect(footer({ git: git({ files: [file()] }) }).primary.key).toBe("agent-commit-pr");
    expect(footer({ git: git({ files: [file()] }), commitMode: "agent-commit" }).primary.key).toBe(
      "agent-commit",
    );
  });

  it("degrades Commit & open PR to Commit & push once a PR is open", () => {
    const f = footer({ git: git({ files: [file()] }), pr: pr() });
    expect(f.primary.key).toBe("agent-commit-push");
    // The radio group still marks the user's pick, on the row it became.
    const mode = group(f, "Commit mode");
    expect(mode?.radio).toBe(true);
    expect(mode?.items.map((i) => i.key)).not.toContain("agent-commit-pr");
    expect(mode?.items.find((i) => i.active)?.key).toBe("agent-commit-push");
  });

  it("keeps every commit mode in the radio group, the primary included", () => {
    const f = footer({ git: git({ files: [file()] }) });
    const mode = group(f, "Commit mode");
    expect(mode?.items.map((i) => i.key)).toEqual([
      "agent-commit",
      "agent-commit-push",
      "agent-commit-pr",
    ]);
    expect(mode?.items.find((i) => i.active)?.key).toBe("agent-commit-pr");
  });

  it("a typed message commits directly and drops the mode group", () => {
    const f = footer({ git: git({ files: [file()] }), customActive: true });
    expect(f.primary.key).toBe("commit-direct");
    expect(group(f, "Commit mode")).toBeUndefined();
    expect(keys(f)).toContain("commit-pr-direct");
  });

  it("resolves conflicts before anything else, with abort behind a second click", () => {
    const f = footer({ git: git({ files: [file("conflicted")] }), pr: pr() });
    expect(f.primary.key).toBe("agent-resolve");
    const abort = f.groups.flatMap((g) => g.items).find((i) => i.key === "abort");
    expect(abort?.confirm).toMatch(/click again/i);
    expect(keys(f)).not.toContain("stash");
  });

  it("pushes unpushed commits even with a PR open — the seam the old footer had", () => {
    const f = footer({
      git: git({ ahead: 3, unpushed: 1 }),
      pr: pr(),
      checks: checks(),
      mergeState: "clean",
    });
    expect(f.primary.key).toBe("push");
    expect(f.primary.label).toBe("Push 1 commit");
    // Merge stays one click away, enabled: the gate really is open.
    expect(group(f, "Pull request")?.items).toContainEqual(
      expect.objectContaining({ key: "merge", disabled: false }),
    );
  });

  it("opens a PR for pushed commits, with the auto-fill PR as the alternate", () => {
    const f = footer({ git: git({ ahead: 2 }) });
    expect(f.primary.key).toBe("agent-open-pr");
    expect(keys(f)).toContain("open-pr");
  });

  it("opens a follow-up PR after a merge", () => {
    const f = footer({ git: git({ ahead: 4, unpushed: 1 }), pr: pr({ state: "merged" }) });
    expect(f.primary).toMatchObject({ key: "agent-open-pr", label: "Open follow-up PR" });
  });

  it("merges a green PR, in green", () => {
    const f = footer({
      git: git({ ahead: 1 }),
      pr: pr(),
      checks: checks(),
      mergeState: "clean",
      comments: { unresolved: [] },
    });
    expect(f.primary).toMatchObject({ key: "merge", tone: "success" });
    expect(keys(f)).not.toContain("merge");
  });

  it("offers to fix failing checks, with Merge still enabled when GitHub allows it", () => {
    const c = checks({
      merge_state: "unstable",
      rollup: "failing",
      failed: 1,
      required_failing: ["test"],
    });
    const f = footer({ git: git({ ahead: 1 }), pr: pr(), checks: c, mergeState: "unstable" });
    expect(f.primary.key).toBe("agent-fix");
    expect(group(f, "Pull request")?.items).toContainEqual(
      expect.objectContaining({ key: "merge", disabled: false }),
    );
  });

  it("updates a branch that is behind or conflicting", () => {
    for (const ms of ["behind", "dirty"] as const) {
      const f = footer({
        git: git({ ahead: 1 }),
        pr: pr(),
        checks: checks({ merge_state: ms }),
        mergeState: ms,
      });
      expect(f.primary.key).toBe("agent-update-branch");
    }
  });

  it("hands review threads waiting on us to the agent", () => {
    const f = footer({
      git: git({ ahead: 1 }),
      pr: pr(),
      checks: checks(),
      mergeState: "clean",
      comments: { unresolved: [thread(false)] },
    });
    expect(f.primary.key).toBe("agent-resolve-comments");
  });

  it("sends human-owned gates to GitHub", () => {
    const review = footer({
      git: git({ ahead: 1 }),
      pr: pr(),
      checks: checks({ merge_state: "blocked" }),
      mergeState: "blocked",
    });
    expect(review.primary.key).toBe("view-pr");
    const draft = footer({
      git: git({ ahead: 1 }),
      pr: pr(),
      checks: checks({ merge_state: "draft" }),
      mergeState: "draft",
    });
    expect(draft.primary).toMatchObject({ key: "view-pr", tone: "ghost" });
    const closed = footer({ git: git({ ahead: 1 }), pr: pr({ state: "closed" }) });
    expect(closed.primary).toMatchObject({ key: "agent-open-pr", label: "Open new PR" });
  });

  it("stays quiet on a clean checkout: pull, or rebase when behind", () => {
    expect(footer({}).primary).toMatchObject({ key: "pull", tone: "ghost" });
    expect(footer({ git: git({ behind: 2 }) }).primary).toMatchObject({
      key: "rebase",
      tone: "ghost",
    });
    expect(footer({ git: git({ ahead: 3 }), pr: pr({ state: "merged" }) }).primary.key).toBe(
      "pull",
    );
  });
});

describe("buildFooter · menu", () => {
  it("never repeats the primary and drops a group that only held it", () => {
    const f = footer({});
    expect(keys(f)).not.toContain("pull");
    expect(keys(f)).toContain("rebase");
  });

  it("puts the destructive actions last, behind a second click", () => {
    const f = footer({ git: git({ files: [file(), file()] }) });
    const last = f.groups[f.groups.length - 1];
    expect(last.title).toBeUndefined();
    expect(last.items.map((i) => i.key)).toEqual(["stash", "discard"]);
    expect(last.items[1]).toMatchObject({ danger: true, confirm: "Discard 2 files? Click again" });
  });

  it("offline: commits locally and offers Connect GitHub instead of push or PR", () => {
    const f = footer({ git: git({ files: [file()] }), githubConnected: false });
    expect(f.primary.key).toBe("agent-commit");
    expect(group(f, "Commit mode")).toBeUndefined();
    expect(keys(f)).toContain("connect-github");
    expect(keys(f)).not.toContain("agent-commit-push");
    expect(keys(f)).toContain("stash");
  });

  it("local-only: offers both publish visibilities", () => {
    const f = footer({ git: git({ ahead: 1 }), hasOrigin: false });
    expect(f.primary.key).toBe("publish");
    expect(keys(f)).toContain("publish-public");
    expect(keys(f)).not.toContain("open-pr");
  });
});

describe("buildFooter · the local reviewer", () => {
  const menu = (
    over: Partial<NonNullable<FooterInput["reviewMenu"]>> = {},
  ): NonNullable<FooterInput["reviewMenu"]> => ({
    state: null,
    reviewerName: "Reviewer",
    builtIn: true,
    refusal: null,
    ...over,
  });

  it("offers a review on any checkout with work, and only when a client passes the menu", () => {
    expect(group(footer({ git: git({ ahead: 1 }) }), "Review")).toBeUndefined();
    expect(group(footer({ git: git(), reviewMenu: menu() }), "Review")).toBeUndefined();
    const f = footer({ git: git({ ahead: 1 }), reviewMenu: menu() });
    expect(group(f, "Review")?.items).toEqual([
      { key: "review-start", label: "Review now with Reviewer", icon: "search" },
    ]);
  });

  it("re-reviews once a verdict exists, stops a running one, and links the transcript", () => {
    const state = {
      agent_id: "fuji",
      subdir: null,
      phase: "clean" as const,
      trigger: "manual" as const,
      reviewer: {
        custom_agent_id: "ca-1",
        name: "Reviewer",
        provider: "codex",
        model: null,
        agent_id: "fuji-reviewer",
      },
      round: 1,
      open: 0,
      resolved: 0,
      since_ms: 0,
      reviewed_signature: "sha",
      error: null,
    };
    const clean = footer({ git: git({ ahead: 1 }), reviewMenu: menu({ state }) });
    expect(group(clean, "Review")?.items.map((i) => [i.key, i.label])).toEqual([
      ["review-start", "Re-review with Reviewer"],
      ["review-open", "Open reviewer transcript"],
    ]);
    const running = footer({
      git: git({ ahead: 1 }),
      reviewMenu: menu({ state: { ...state, phase: "reviewing" } }),
    });
    expect(group(running, "Review")?.items[0]).toMatchObject({ key: "review-stop" });
    // A start the host holds for the coder's turn is cancelled the same way.
    const queued = footer({
      git: git({ ahead: 1 }),
      reviewMenu: menu({ state: { ...state, phase: "queued" } }),
    });
    expect(group(queued, "Review")?.items[0]).toMatchObject({
      key: "review-stop",
      label: "Cancel queued review",
    });
  });

  it("is offered disabled, with the reason, on a host that can't run one", () => {
    const refusal = "This host is too old to run a local reviewer. Update it.";
    const f = footer({
      git: git({ files: [file()] }),
      reviewMenu: menu({ reviewerName: null, refusal }),
    });
    expect(group(f, "Review")?.items[0]).toMatchObject({
      key: "review-start",
      label: "Review now",
      disabled: true,
      reason: refusal,
    });
  });

  it("offers the review with no custom reviewer too: the host's built-in one runs", () => {
    const f = footer({
      git: git({ files: [file()] }),
      reviewMenu: menu({ reviewerName: null }),
    });
    expect(group(f, "Review")?.items).toEqual([
      { key: "review-start", label: "Review now", icon: "search" },
    ]);
  });

  it("offers to set one up where nobody would review: no custom reviewer, on a host with no built-in one", () => {
    const f = footer({
      git: git({ files: [file()] }),
      reviewMenu: menu({ reviewerName: null, builtIn: false }),
    });
    expect(group(f, "Review")?.items).toEqual([
      { key: "review-setup", label: "Set up a reviewer", icon: "search" },
    ]);
    // A custom reviewer is enough there.
    const custom = footer({
      git: git({ files: [file()] }),
      reviewMenu: menu({ builtIn: false }),
    });
    expect(group(custom, "Review")?.items[0]).toMatchObject({
      key: "review-start",
      label: "Review now with Reviewer",
    });
  });

  it("names who would review now, not who reviewed last", () => {
    // A round by a custom agent, then the pick went back to the built-in one.
    const last = {
      phase: "clean",
      reviewer: { custom_agent_id: "ca-1", name: "Architect", agent_id: "rev-1" },
    } as ReviewState;
    const f = footer({
      git: git({ files: [file()] }),
      reviewMenu: menu({ state: last, reviewerName: null }),
    });
    expect(group(f, "Review")?.items).toEqual([
      { key: "review-start", label: "Re-review", icon: "search" },
      // The last round's transcript is still the one to open.
      { key: "review-open", label: "Open reviewer transcript", icon: "notebookPen" },
    ]);
  });

  describe("a PR ready to merge", () => {
    const ready: Partial<FooterInput> = {
      git: git({ ahead: 1 }),
      pr: pr(),
      checks: checks(),
      mergeState: "clean",
    };
    const inPhase = (phase: ReviewState["phase"]) => menu({ state: { phase } as ReviewState });

    it("holds the merge primary while a review is queued or running, keeping it in the menu", () => {
      for (const p of ["queued", "reviewing"] as const) {
        const f = footer({ ...ready, reviewMenu: inPhase(p) });
        expect(f.primary).toMatchObject({ key: "review-wait", label: "Reviewing…", tone: "ghost" });
        expect(group(f, "Pull request")?.items).toContainEqual(
          expect.objectContaining({ key: "merge", disabled: false }),
        );
      }
    });

    it("asks for the merge once the review is over, however it ended", () => {
      for (const p of ["idle", "clean", "findings", "stale", "failed"] as const) {
        expect(footer({ ...ready, reviewMenu: inPhase(p) }).primary.key).toBe("merge");
      }
    });

    it("asks for the merge with no local review in play", () => {
      expect(footer({ ...ready, reviewMenu: menu() }).primary.key).toBe("merge");
      expect(footer({ ...ready, reviewMenu: menu({ reviewerName: null }) }).primary.key).toBe(
        "merge",
      );
      // A client with no reviewer to offer (the phone) passes no menu at all.
      expect(footer(ready).primary.key).toBe("merge");
    });

    it("still gives way to connecting GitHub first", () => {
      const f = footer({ ...ready, githubConnected: false, reviewMenu: inPhase("reviewing") });
      expect(f.primary.key).toBe("connect-github");
    });
  });

  describe("any other next step, while a review is running", () => {
    const inPhase = (phase: ReviewState["phase"]) => menu({ state: { phase } as ReviewState });
    const failing = checks({
      merge_state: "unstable",
      rollup: "failing",
      failed: 1,
      required_failing: ["test"],
    });
    const cases: [string, string, Partial<FooterInput>][] = [
      [
        "failing checks",
        "agent-fix",
        { git: git({ ahead: 1 }), pr: pr(), checks: failing, mergeState: "unstable" },
      ],
      ["a conflict", "agent-resolve", { git: git({ files: [file("conflicted")] }), pr: pr() }],
      [
        "unanswered comments",
        "agent-resolve-comments",
        {
          git: git({ ahead: 1 }),
          pr: pr(),
          checks: checks(),
          mergeState: "clean",
          comments: { unresolved: [thread(false)] },
        },
      ],
      ["uncommitted work", "agent-commit-pr", { git: git({ files: [file()] }) }],
      [
        "a branch to update",
        "agent-update-branch",
        {
          git: git({ ahead: 1 }),
          pr: pr(),
          checks: checks({ merge_state: "behind" }),
          mergeState: "behind",
        },
      ],
      ["a clean tree", "pull", { git: git() }],
    ];

    it.each(cases)("holds the primary on %s, which runs again afterwards", (_, key, over) => {
      expect(footer({ ...over, reviewMenu: menu() }).primary.key).toBe(key);
      for (const phase of ["queued", "reviewing"] as const) {
        expect(footer({ ...over, reviewMenu: inPhase(phase) }).primary.key).toBe("review-wait");
      }
    });

    it("leaves a push alone: it sends the same commits and changes nothing being read", () => {
      const f = footer({
        git: git({ ahead: 1, unpushed: 1 }),
        pr: pr(),
        reviewMenu: inPhase("reviewing"),
      });
      expect(f.primary.key).toBe("push");
    });

    it("keeps a way to stop the review in the menu", () => {
      const f = footer({
        git: git({ ahead: 1 }),
        pr: pr(),
        checks: failing,
        mergeState: "unstable",
        reviewMenu: inPhase("reviewing"),
      });
      expect(group(f, "Review")?.items[0]).toMatchObject({ key: "review-stop" });
    });
  });

  it("hands the reviewer's pre-PR findings to the agent as the primary", () => {
    const f = footer({
      git: git({ ahead: 1 }),
      comments: { unresolved: [{ ...thread(false), source: "local" }] },
      reviewMenu: menu(),
    });
    expect(f.primary.key).toBe("agent-resolve-comments");
  });
});

// The focused PR's lane while the working tree is on another branch: the
// footer is about that PR, and nothing in it works on the tree.
describe("buildFooter · a lane the tree isn't on", () => {
  const offTree = { lane: { tree: false, focused: true } };
  // The tree, on its own branch, has everything a footer would otherwise ask
  // for first: a file to commit and commits to push.
  const busyTree = git({ branch: "other", files: [file()], unpushed: 2, ahead: 2, behind: 1 });

  it("offers the PR's merge, whatever the tree holds", () => {
    const f = footer({
      ...offTree,
      git: busyTree,
      pr: pr({ branch: "feat" }),
      checks: checks(),
      mergeState: "clean",
    });
    expect(f.primary.key).toBe("merge");
    // Nothing of the tree's: no commit mode, no push, pull or rebase.
    expect(keys(f)).toEqual(["checkout-pr"]);
  });

  it("keeps the PR's own remediations and drops the tree's", () => {
    const f = footer({
      ...offTree,
      git: busyTree,
      pr: pr({ branch: "feat" }),
      checks: checks({ merge_state: "behind" }),
      mergeState: "behind",
    });
    expect(f.groups.map((g) => g.title)).toEqual(["Pull request"]);
    expect(keys(f)).toEqual(["merge", "agent-update-branch"]);
  });

  it("offers the way onto the PR's branch, in the menu while the merge is the next step", () => {
    const f = footer({
      ...offTree,
      git: busyTree,
      pr: pr({ branch: "feat" }),
      checks: checks({ merge_state: "behind" }),
      mergeState: "behind",
    });
    // The agent would update the branch in it, so checking it out comes first.
    expect(f.primary).toMatchObject({ key: "checkout-pr", label: "Check out feat" });
    expect(keys(f)).not.toContain("checkout-pr");

    const ready = footer({
      ...offTree,
      git: busyTree,
      pr: pr({ branch: "feat" }),
      checks: checks(),
      mergeState: "clean",
    });
    expect(ready.primary.key).toBe("merge");
    expect(group(ready, "Branch")?.items.map((i) => i.key)).toEqual(["checkout-pr"]);
  });

  it("never offers a checkout on the lane the tree is on", () => {
    const f = footer({
      git: git({ ahead: 1 }),
      pr: pr({ branch: "feat" }),
      checks: checks({ merge_state: "behind" }),
      mergeState: "behind",
    });
    expect(f.primary.key).toBe("agent-update-branch");
    expect(keys(f)).not.toContain("checkout-pr");
  });

  it("points at the PR's page once it is merged or closed, not at a sync of the tree", () => {
    for (const state of ["merged", "closed"] as const) {
      const f = footer({ ...offTree, git: busyTree, pr: pr({ branch: "feat", state }) });
      expect(f.primary).toMatchObject({ key: "view-pr", tone: "ghost" });
      expect(f.groups).toEqual([]);
    }
  });
});

// A lane only looked at: another PR of the checkout than the focused one.
describe("focusFooter", () => {
  it("switches to an open PR on another branch, with focusing alone in the menu", () => {
    const f = focusFooter({ pr: pr({ branch: "feat-b" }), tree: false });
    expect(f.primary).toMatchObject({ key: "checkout-pr", label: "Switch to this PR" });
    expect(keys(f)).toEqual(["focus-pr", "view-pr"]);
  });

  it("only focuses when there is no branch to move to", () => {
    const lanes = [
      // The tree is already on the PR's branch.
      { pr: pr({ branch: "feat" }), tree: true },
      // Settled: its branch is history.
      { pr: pr({ branch: "feat-b", state: "merged" as const }), tree: false },
      { pr: pr({ branch: "feat-b", state: "closed" as const }), tree: false },
      // An older snapshot that never recorded the branch.
      { pr: pr(), tree: false },
    ];
    for (const lane of lanes) {
      const f = focusFooter(lane);
      expect(f.primary.key).toBe("focus-pr");
      expect(keys(f)).toEqual(["view-pr"]);
    }
  });
});
