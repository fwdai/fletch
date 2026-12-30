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
  it("offers the sign-in when the account's login is what stopped the agent", () => {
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
    expect(text).toContain("Claude Code account work needs you to sign in");
    expect(text).toContain("Sign in");
    expect(text).toContain("Try again");
    expect(text).not.toContain("stopped unexpectedly");
  });

  // Nothing sees a credential set up by hand, so nothing can promise to
  // carry on from it: the host's instructions, and Try again.
  it("gives a provider with no sign-in command the host's instructions and Try again", () => {
    const setup =
      "Sign-in needed: No Pi credentials for Linux VMs. Sign in with `pi` on the host (writes ~/.pi/agent/auth.json) or set a provider API key (e.g. ANTHROPIC_API_KEY or OPENAI_API_KEY).";
    const { container } = render(
      <LaunchBanner agent={agent({ provider: "pi", error_kind: "auth", last_error: setup })} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain(setup);
    expect(text).toContain("click Try again once that is set up");
    expect(text).not.toContain("as soon as you are signed in");
    expect(text).toContain("Providers settings");
  });

  it("promises to carry on by itself only after a sign-in a host runs", () => {
    const { container } = render(
      <LaunchBanner agent={agent({ error_kind: "auth", last_error: "Sign-in needed: gone" })} />,
    );
    const text = container.textContent ?? "";
    expect(text).toContain("as soon as you are signed in");
    expect(text).not.toContain("Sign-in needed: gone");
  });

  it("names the provider alone for its default login", () => {
    const { container } = render(<LaunchBanner agent={agent({ error_kind: "auth" })} />);
    expect(container.textContent).toContain("Claude Code needs you to sign in");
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
