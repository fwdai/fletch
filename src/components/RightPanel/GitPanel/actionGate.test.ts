// One gate for every action the footer offers — the primary and each menu row
// alike — and the same gate the dispatch re-runs. Which key maps to which host
// op is `actionGates.test.ts`'s subject; here the environment reasons are read
// through `actionGateReason` so the wording has one home.

import { describe, expect, it } from "vitest";
import { V2_DEFAULT_OPS } from "@/remote/types";
import type { EnvironmentEntry } from "@/store/environments";
import { type GateContext, gateAction } from "./actionGate";
import { actionGateReason } from "./actionGates";

const local: EnvironmentEntry = {
  id: "local",
  name: "This Mac",
  kind: "local",
  connection: "connected",
};
/** A host from before the Git panel's ops — every gated key is closed on it. */
const oldHost: EnvironmentEntry = {
  id: "host-key-1",
  name: "Cloud box",
  kind: "remote",
  connection: "connected",
  protocol: { version: 2, ops: [...V2_DEFAULT_OPS], events: [], features: [] },
};

/** The desktop's host refusal for `env`, as `useFooterModel` passes it. */
const refusalOf = (env: EnvironmentEntry) => (key: string) => actionGateReason(env, key);

const open: GateContext = {
  hostRefusal: refusalOf(local),
  laneBranch: "feat/first",
  checkoutBranch: "feat/first",
  mergeAllowed: true,
  delegationActive: false,
  busy: false,
  writing: false,
  reviewActive: false,
  agentWorking: false,
  treeDirty: false,
  primaryCheckout: true,
  workSinceMerge: false,
};
const reason = (key: string, over: Partial<GateContext> = {}) =>
  gateAction(key, { ...open, ...over })?.reason ?? null;

describe("gateAction", () => {
  it("leaves an action alone with nothing against it", () => {
    for (const key of ["agent-commit", "push", "merge", "agent-fix", "archive", "focus-pr"]) {
      expect(gateAction(key, open)).toBeNull();
    }
  });

  it("lets the local reviewer start, stop and open while the agent works — the host queues it", () => {
    for (const key of ["review-start", "review-stop", "review-open", "review-setup"]) {
      expect(gateAction(key, { ...open, delegationActive: true, busy: true })).toBeNull();
    }
    // A start reads the tree, so it waits for the client's own writes to
    // land. Nothing else here reads it.
    expect(gateAction("review-start", { ...open, writing: true })).toMatchObject({ quiet: true });
    for (const key of ["review-stop", "review-open", "view-pr", "focus-pr"]) {
      expect(gateAction(key, { ...open, writing: true })).toBeNull();
    }
    // …but not on a host that has no reviewer to run.
    expect(reason("review-start", { hostRefusal: refusalOf(oldHost) })).toBe(
      actionGateReason(oldHost, "review-start"),
    );
  });

  describe("while a local review holds the checkout", () => {
    const reviewing = { ...open, reviewActive: true };

    it("closes everything that could change the code it is reading, and says why", () => {
      for (const key of [
        "agent-commit",
        "agent-commit-push",
        "agent-commit-pr",
        "agent-open-pr",
        "agent-resolve",
        "agent-update-branch",
        "agent-fix",
        "agent-resolve-comments",
        "commit-direct",
        "commit-pr-direct",
        "pull",
        "rebase",
        "stash",
        "discard",
        "abort",
        "clear-config",
        "delete-branch",
        "archive",
      ]) {
        expect(gateAction(key, reviewing)?.reason).toContain("local review");
      }
    });

    it("closes what no one has said is safe: the list is what stays open, not what closes", () => {
      expect(gateAction("a-key-added-tomorrow", reviewing)).not.toBeNull();
    });

    it("keeps its own waiting primary inert, and not quietly", () => {
      const gate = gateAction("review-wait", reviewing);
      expect(gate?.reason).toContain("Stop it");
      expect(gate?.quiet).toBeUndefined();
    });

    it("leaves open what doesn't touch the code", () => {
      for (const key of [
        "view-pr",
        "focus-pr",
        "connect-github",
        "review-stop",
        "review-open",
        "merge",
        "push",
        "open-pr",
        "publish",
        "publish-public",
      ]) {
        expect(gateAction(key, reviewing)).toBeNull();
      }
    });

    it("gates nothing once it is over", () => {
      expect(gateAction("agent-fix", open)).toBeNull();
    });
  });

  it("explains a host that cannot run the op, for any key", () => {
    for (const key of ["merge", "pull", "agent-commit-push", "focus-pr"]) {
      expect(reason(key, { hostRefusal: refusalOf(oldHost) })).toBe(actionGateReason(oldHost, key));
    }
    // `push` has been on the wire since v1 — not the environment's business.
    expect(reason("push", { hostRefusal: refusalOf(oldHost) })).toBeNull();
  });

  it("keeps a PR-bound action off a tree on another branch, wherever it is offered", () => {
    // The user focused an older PR; the tree is still on the newer one's branch.
    const elsewhere = { laneBranch: "feat/first", checkoutBranch: "feat/second" };
    const why = "Checkout is on feat/second; this PR's branch is feat/first";
    for (const key of [
      "agent-fix",
      "agent-update-branch",
      "agent-resolve-comments",
      "archive",
      "delete-branch",
    ]) {
      expect(reason(key, elsewhere)).toBe(why);
    }
    // Work on the checkout itself acts on the branch checked out; merge and
    // view-pr act on GitHub alone.
    for (const key of ["agent-commit", "agent-commit-push", "push", "pull", "merge", "view-pr"]) {
      expect(reason(key, elsewhere)).toBeNull();
    }
    // One side unknown: nothing to say.
    expect(reason("agent-fix", { laneBranch: null })).toBeNull();
    expect(reason("agent-fix", { checkoutBranch: null })).toBeNull();
  });

  it("keeps agent-scoped actions on the primary repo's lane", () => {
    for (const key of ["publish", "publish-public", "archive"]) {
      expect(reason(key, { primaryCheckout: false })).toMatch(/primary repo/);
      expect(reason(key)).toBeNull();
    }
    // A secondary's own branch can still be pushed, pulled and deleted.
    for (const key of ["push", "pull", "delete-branch", "agent-commit-pr"]) {
      expect(reason(key, { primaryCheckout: false })).toBeNull();
    }
  });

  it("keeps a merged branch's ends apart: scope gates archive, not delete-branch", () => {
    // A secondary repo's merged PR: the workspace is archived from the primary,
    // but this checkout's own branch can still be deleted.
    expect(reason("archive", { primaryCheckout: false })).toMatch(/primary repo/);
    expect(reason("delete-branch", { primaryCheckout: false })).toBeNull();
    // Work since the merge that only this checkout holds stops both.
    for (const key of ["archive", "delete-branch"]) {
      expect(reason(key, { workSinceMerge: true })).toMatch(/since the merge/);
    }
    expect(reason("push", { workSinceMerge: true })).toBeNull();
  });

  it("closes Merge with the gate, loudly enough for a menu row's tooltip", () => {
    expect(reason("merge", { mergeAllowed: false })).toMatch(/merge gate/);
    expect(gateAction("merge", { ...open, mergeAllowed: false })?.quiet).toBeUndefined();
  });

  it("is quiet about the transient blocks the bar already narrates", () => {
    expect(gateAction("loading", open)).toMatchObject({ quiet: true });
    expect(gateAction("agent-commit", { ...open, delegationActive: true })).toMatchObject({
      quiet: true,
    });
    // An action of ours in flight holds the rest the same way, and the lock
    // lives in the store, so it holds across a remount of the section.
    expect(gateAction("push", { ...open, busy: true })).toMatchObject({ quiet: true });
    // A working agent, or our own push, is no reason to keep a page, the
    // focus or the connect flow from the user: none of them touch the checkout.
    for (const key of ["view-pr", "focus-pr", "connect-github"]) {
      expect(gateAction(key, { ...open, delegationActive: true })).toBeNull();
      expect(gateAction(key, { ...open, busy: true })).toBeNull();
    }
    // …but the host gate still applies to them.
    expect(reason("focus-pr", { hostRefusal: refusalOf(oldHost), delegationActive: true })).toBe(
      actionGateReason(oldHost, "focus-pr"),
    );
  });

  // Moving the tree to another branch is the one action that needs the
  // checkout to itself and its tree clean.
  describe("checkout-pr", () => {
    const other = { laneBranch: "feat/second" };

    it("is open on a clean, idle checkout", () => {
      expect(gateAction("checkout-pr", { ...open, ...other })).toBeNull();
    });

    it("waits for the agent, a delegation and a local review", () => {
      expect(reason("checkout-pr", { ...other, agentWorking: true })).toMatch(/agent is working/);
      expect(
        gateAction("checkout-pr", { ...open, ...other, delegationActive: true }),
      ).not.toBeNull();
      expect(reason("checkout-pr", { ...other, reviewActive: true })).toMatch(/local review/);
    });

    it("refuses to carry uncommitted work across, naming the branch it is on", () => {
      expect(reason("checkout-pr", { ...other, treeDirty: true })).toBe(
        "Commit or stash the changes on feat/first first",
      );
    });

    it("closes on a host without the op", () => {
      expect(reason("checkout-pr", { ...other, hostRefusal: refusalOf(oldHost) })).toBe(
        actionGateReason(oldHost, "checkout-pr"),
      );
    });

    it("leaves focusing alone open in every one of those states", () => {
      const held = { ...open, ...other, agentWorking: true, treeDirty: true, reviewActive: true };
      expect(gateAction("focus-pr", held)).toBeNull();
    });
  });
});
