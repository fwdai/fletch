import { describe, expect, it } from "vitest";
import type { GitState, PrChecks, PrComment, PrState, RoadmapItem } from "@/api";
import { buildLadder, type LadderInput } from "@/components/RightPanel/GitPanel/ladderModel";
import type { ViewItem } from "@/components/Workspace/messages/pair";
import { SYSTEM_TURN_MARKER } from "@/util/instructions";
import {
  changesOf,
  opensOnWork,
  outcomeOf,
  pendingQuestion,
  stageOf,
  tailSteps,
  titleOf,
} from "./select";

const git = (over: Partial<GitState> = {}): GitState => ({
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
});
const file = { path: "a.ts", kind: "modified", staged: false, additions: 3, deletions: 1 } as const;
const pr = (over: Partial<PrState> = {}): PrState => ({
  number: 41,
  url: "https://x/41",
  state: "open",
  title: "t",
  mergeable: "mergeable",
  ...over,
});
const checks = (over: Partial<PrChecks> = {}): PrChecks => ({
  merge_state: "clean",
  rollup: "passing",
  total: 3,
  passed: 3,
  failed: 0,
  pending: 0,
  required_failing: [],
  runs: [],
  ...over,
});
const thread = { url: "u", author: "r", is_bot: true, body: "b", replies: 0 } as PrComment;

/** The stage of the ladder `buildLadder` draws for `input`. */
const stage = (input: Partial<LadderInput>) =>
  stageOf(
    buildLadder({
      git: git(),
      pr: null,
      checks: null,
      mergeState: null,
      comments: null,
      base: "main",
      ...input,
    }),
  );

describe("stageOf", () => {
  it("is nothing before the checkout's git state has loaded", () => {
    expect(stageOf([])).toBeNull();
  });

  it("is the brief with nothing changed yet", () => {
    expect(stage({})).toBe("brief");
  });

  it("is the build once there is work and no pull request", () => {
    expect(stage({ git: git({ files: [file] }) })).toBe("build");
    expect(stage({ git: git({ ahead: 2, unpushed: 2 }) })).toBe("build");
    // Pushed, waiting on a proposal.
    expect(stage({ git: git({ ahead: 2 }) })).toBe("build");
  });

  it("verifies an open pull request while anything on it runs or wants attention", () => {
    const open = { git: git({ ahead: 2 }), pr: pr(), comments: { unresolved: [] } };
    expect(stage({ ...open, checks: checks({ rollup: "pending", pending: 2, passed: 1 }) })).toBe(
      "verify",
    );
    expect(stage({ ...open, checks: checks({ rollup: "failing", failed: 1, passed: 2 }) })).toBe(
      "verify",
    );
    expect(
      stage({
        ...open,
        checks: checks(),
        comments: { unresolved: [{ ...thread, we_replied_last: false }] },
      }),
    ).toBe("verify");
    expect(
      stage({ ...open, checks: checks({ merge_state: "behind" }), mergeState: "behind" }),
    ).toBe("verify");
  });

  it("is the review when nothing stands in the way of the merge", () => {
    expect(
      stage({ git: git({ ahead: 2 }), pr: pr(), checks: checks(), comments: { unresolved: [] } }),
    ).toBe("review");
  });

  it("is back at the build with new work on top of an open pull request", () => {
    expect(
      stage({
        git: git({ ahead: 2, files: [file] }),
        pr: pr(),
        checks: checks(),
        comments: { unresolved: [] },
      }),
    ).toBe("build");
  });

  it("ships once the pull request merged, and builds again on work since", () => {
    expect(stage({ git: git({ ahead: 2 }), pr: pr({ state: "merged" }) })).toBe("ship");
    expect(stage({ git: git({ ahead: 3, unpushed: 1 }), pr: pr({ state: "merged" }) })).toBe(
      "build",
    );
  });

  it("builds again on uncommitted work over a merged pull request", () => {
    expect(
      stage({
        git: git({ files: [file], additions: 3, deletions: 1 }),
        pr: pr({ state: "merged" }),
      }),
    ).toBe("build");
  });
});

describe("titleOf", () => {
  it("is the item's title and why for an agent working one", () => {
    const item = { title: "Portal sync", why: "Land in the portal" } as RoadmapItem;
    expect(titleOf({ title: "x", task: "y" }, item)).toEqual({
      title: "Portal sync",
      why: "Land in the portal",
    });
  });

  it("is the agent's title over its first prompt as the user wrote it", () => {
    const task = `${SYSTEM_TURN_MARKER}\nFix the login\n<fletch-system>be terse</fletch-system>`;
    expect(titleOf({ title: "Login fix", task }, null)).toEqual({
      title: "Login fix",
      why: "Fix the login",
    });
    expect(titleOf({ title: null, task: "Fix the login\nand the logout" }, null).title).toBe(
      "Fix the login",
    );
    expect(titleOf({ title: null, task: "" }, null)).toEqual({ title: "Untitled", why: null });
  });
});

describe("opensOnWork", () => {
  it("is a sidebar workspace's, not a chat a surface owns", () => {
    expect(opensOnWork({}, true)).toBe(true);
    expect(opensOnWork({}, false)).toBe(false);
    expect(opensOnWork({ purpose: "roadmap-pm" }, true)).toBe(false);
    expect(opensOnWork({ owner_run_id: "r1" }, true)).toBe(false);
  });
});

const user = (text: string): ViewItem => ({ kind: "user_message", text });
const say = (text: string): ViewItem => ({ kind: "agent_message", text });
const read = (id: string, done = true): ViewItem => ({
  kind: "tool_pair",
  call: { kind: "tool_call", id, name: "Read", input: { file_path: `/${id}` } },
  result: done ? { kind: "tool_result", tool_use_id: id, content: "x", is_error: false } : null,
});
const ask = (id: string, answered = false): ViewItem => ({
  kind: "tool_pair",
  call: { kind: "tool_call", id, name: "AskUserQuestion", input: { questions: [] } },
  result: answered
    ? { kind: "tool_result", tool_use_id: id, content: "ok", is_error: false }
    : null,
});

describe("pendingQuestion", () => {
  it("is the open turn's unanswered question, even with a follow-up queued under it", () => {
    const q = ask("q2");
    const items = [user("one"), ask("q1"), say("a"), user("two"), read("r"), q];
    expect(pendingQuestion(items, 3)).toBe(q);
    const queued: ViewItem = { kind: "queued_message", text: "also" };
    expect(pendingQuestion([...items, queued], 3)).toBe(q);
  });

  it("is nothing once answered, or for an earlier turn's", () => {
    expect(pendingQuestion([user("one"), ask("q1", true)], 0)).toBeNull();
    expect(pendingQuestion([user("one"), ask("q1"), user("two"), say("b")], 2)).toBeNull();
  });
});

describe("tailSteps", () => {
  it("is the run of steps the log ends on, a queued follow-up aside", () => {
    const a = read("a");
    const b = read("b", false);
    const queued: ViewItem = { kind: "queued_message", text: "also" };
    expect(tailSteps([user("go"), say("on it"), a, b, queued])).toEqual([a, b]);
    expect(tailSteps([user("go"), a, say("done")])).toEqual([]);
  });
});

describe("outcomeOf", () => {
  const items = [user("one"), read("a"), say("looking"), read("b"), say("Done: it works.")];

  it("is the closing words of the latest turn that has ended", () => {
    expect(outcomeOf(items, false)).toBe("Done: it works.");
    expect(outcomeOf([...items, user("two"), read("c")], true)).toBe("Done: it works.");
  });

  it("is nothing while the first turn runs, or when it said nothing", () => {
    expect(outcomeOf(items, true)).toBeNull();
    expect(outcomeOf([user("one"), read("a")], false)).toBeNull();
  });
});

describe("changesOf", () => {
  it("is the tree's uncommitted diff, from the git state before the shortstats", () => {
    const stats = { additions: 9, deletions: 9, file_count: 9 };
    expect(changesOf(git({ files: [file], additions: 3, deletions: 1 }), stats)).toEqual({
      files: 1,
      additions: 3,
      deletions: 1,
    });
    expect(changesOf(null, stats)).toEqual({ files: 9, additions: 9, deletions: 9 });
    expect(changesOf(git(), stats)).toBeNull();
    expect(changesOf(null, null)).toBeNull();
  });
});
