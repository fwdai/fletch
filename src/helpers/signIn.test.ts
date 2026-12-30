// An agent whose session expired waits for its user: every surface asks
// `needsSignIn`, and none shows a failure.

import { describe, expect, it } from "vitest";
import { agentDotStatus } from "@/components/TitleBar/WorkspaceStatus/derive";
import { needsSignIn, sessionExpired } from "./signIn";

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
