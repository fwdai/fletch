// @vitest-environment happy-dom
// Which notice an agent resting in `error` gets: a missing login offers the
// sign-in, and only a failure of the process is called one.

import { describe, expect, it } from "vitest";
import type { AgentRecord } from "@/api";
import { render } from "@/test/render";
import { draftDetail } from "../DraftSignInNotice";
import { LaunchBanner } from ".";

const agent = (over: Partial<AgentRecord> = {}): AgentRecord => ({
  id: "a1",
  project_id: "p1",
  name: "mallorca",
  provider: "claude",
  repos: [{ repo_path: "/repos/acme", subdir: "" }],
  task: "",
  status: "error",
  created_at: "2026-12-30T00:00:00Z",
  ...over,
});

describe("LaunchBanner", () => {
  // An expired session is the agent waiting for its user, not a failure:
  // one sentence, one button, nothing of the host's error text.
  it("asks for the sign-in when the session expired, and shows no error", () => {
    const { container } = render(
      <LaunchBanner
        agent={agent({
          account: "work",
          error_kind: "auth",
          last_error: "Sign-in needed: This Claude login has expired or was revoked.",
        })}
      />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain("It looks like your Claude Code session for work has expired.");
    expect(text).toContain("Sign in to continue.");
    expect(container.querySelectorAll("button")).toHaveLength(1);
    expect(container.querySelector("button")?.textContent).toBe("Sign in");
    expect(text).not.toContain("Sign-in needed");
    expect(text).not.toContain("stopped unexpectedly");
    expect(text).not.toContain("Try again");
  });

  it("names the provider alone for its default login", () => {
    const { container } = render(<LaunchBanner agent={agent({ error_kind: "auth" })} />);
    expect(container.textContent).toContain("It looks like your Claude Code session has expired.");
  });

  // Nothing sees a credential set up by hand, so nothing can carry on from
  // it by itself: the host's instructions, and Try again.
  it("gives a provider with no sign-in command the host's instructions and Try again", () => {
    const setup =
      "Sign-in needed: No Pi credentials for Linux VMs. Sign in with `pi` on the host (writes ~/.pi/agent/auth.json) or set a provider API key (e.g. ANTHROPIC_API_KEY or OPENAI_API_KEY).";
    const { container } = render(
      <LaunchBanner agent={agent({ provider: "pi", error_kind: "auth", last_error: setup })} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain(setup);
    expect(text).toContain("Pi needs a credential");
    expect(text).toContain("Try again once that is set up");
    expect(text).not.toContain("session has expired");
    expect(text).toContain("Providers settings");
  });

  it("reports any other failure with its reason and a Resume", () => {
    const { container } = render(
      <LaunchBanner agent={agent({ error_kind: null, last_error: "exit status: 139" })} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain("Agent stopped unexpectedly");
    expect(text).toContain("exit status: 139");
    expect(text).toContain("Resume");
  });

  it("treats a host too old to name the kind as a failure of the process", () => {
    const { container } = render(<LaunchBanner agent={agent({ last_error: "boom" })} />);
    expect(container.textContent).toContain("Agent stopped unexpectedly");
  });
});

describe("draftDetail", () => {
  it("promises a held message only where the host holds one for the sign-in", () => {
    expect(draftDetail("claude")).toContain("You can still send");
    expect(draftDetail("codex")).toContain("You can still send");
    for (const provider of ["opencode", "cursor"]) {
      expect(draftDetail(provider)).toContain("Sign in before you send");
      expect(draftDetail(provider)).not.toContain("once you sign in");
    }
  });
});
