// An agent whose session expired waits for its user: every surface asks
// `needsSignIn`, and none shows a failure.

import { describe, expect, it } from "vitest";
import { agentDotStatus } from "@/components/TitleBar/WorkspaceStatus/derive";
import { failurePatch, needsSignIn, sessionExpired, signInAsk } from "./signIn";

describe("needsSignIn", () => {
  it("is the host's sign-in kind of error, and no other state", () => {
    expect(needsSignIn({ status: "error", error_kind: "auth" })).toBe(true);
    expect(needsSignIn({ status: "error", error_kind: null })).toBe(false);
    expect(needsSignIn({ status: "error" })).toBe(false);
    // A kind left on a record that has moved on means nothing.
    expect(needsSignIn({ status: "idle", error_kind: "auth" })).toBe(false);
  });
});

describe("sessionExpired", () => {
  it("names the provider, and the account when it is not the provider's own", () => {
    expect(sessionExpired({ provider: "claude" })).toBe(
      "It looks like your Claude Code session has expired.",
    );
    expect(sessionExpired({ provider: "codex", account: "work" })).toBe(
      "It looks like your Codex session for work has expired.",
    );
    expect(sessionExpired({ provider: "claude", account: "default" })).toBe(
      "It looks like your Claude Code session has expired.",
    );
  });
});

describe("agentDotStatus", () => {
  it("shows an agent that needs a sign-in as waiting for its user, not failed", () => {
    expect(agentDotStatus({ status: "error", error_kind: "auth" }, undefined)).toBe("waiting");
    expect(agentDotStatus({ status: "error", error_kind: null }, undefined)).toBe("error");
    expect(agentDotStatus({ status: "running" }, { t1: "AskUserQuestion" })).toBe("waiting");
    expect(agentDotStatus({ status: "running" }, undefined)).toBe("running");
  });
});

// The desktop banner and the phone's card both render this.
describe("signInAsk", () => {
  it("asks for a sign-in the host follows up by itself, where the provider has one", () => {
    const ask = signInAsk({ provider: "codex", account: "work", last_error: "Sign-in needed: x" });
    expect(ask).toEqual({
      title: "It looks like your Codex session for work has expired.",
      detail: "Sign in to continue.",
      automatic: true,
    });
  });

  // Nothing sees a credential set up by hand: the host's instructions, and a
  // retry that is the user's to make.
  it("gives a provider with no sign-in command the host's instructions and a retry", () => {
    const setup = "Sign-in needed: No Pi credentials for Linux VMs. Set a provider API key.";
    const ask = signInAsk({ provider: "pi", last_error: setup });
    expect(ask.automatic).toBe(false);
    expect(ask.title).toBe("Pi needs a credential");
    expect(ask.detail).toContain(setup);
    expect(ask.detail).toContain("Try again once that is set up");
    expect(signInAsk({ provider: "pi" }).detail).toContain("Try again once that is set up");
  });
});

// Every copy of a record a client keeps (the sidebar's, a planning chat's, a
// list read while the status arrived) takes its failure by this one rule.
describe("failurePatch", () => {
  const setup = "Sign-in needed: No Pi credentials for Linux VMs. Set a provider API key.";
  const waiting = { status: "error", last_error: setup, error_kind: "auth" } as const;
  type Failure = { last_error?: string | null; error_kind?: string | null };
  const recordAfter = (record: Failure, ...events: Parameters<typeof failurePatch>[0][]) => {
    let out = record;
    for (const e of events) out = { ...out, ...failurePatch(e) };
    return out;
  };

  it("takes the text of an error and the kind it came with", () => {
    expect(recordAfter({}, waiting)).toEqual({ last_error: setup, error_kind: "auth" });
  });

  // A turn settled at rest announces the error again with nothing else: the
  // setup instructions and the sign-in kind must both still be there.
  it("keeps the failure when the error is announced again without its text", () => {
    const again = recordAfter({}, waiting, { status: "error" });
    expect(again).toEqual({ last_error: setup, error_kind: "auth" });
    expect(
      recordAfter({}, waiting, { status: "error", last_error: null, error_kind: null }),
    ).toEqual(again);
  });

  it("never keeps one failure's kind for another's text", () => {
    const crashed = recordAfter({}, waiting, { status: "error", last_error: "exit status: 139" });
    expect(crashed).toEqual({ last_error: "exit status: 139", error_kind: null });
  });

  it("clears the failure with any other status", () => {
    for (const status of ["spawning", "running", "idle", "stopped"] as const) {
      expect(recordAfter({}, waiting, { status })).toEqual({ last_error: null, error_kind: null });
    }
  });
});
