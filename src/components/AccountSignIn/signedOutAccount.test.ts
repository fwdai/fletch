import { describe, expect, it } from "vitest";
import type { ProviderAccount, ProviderAuthStatus } from "@/api/types/providers";
import type { HostProvider } from "@/remote/types";
import type { EnvironmentEntry } from "@/store/environments";
import { launchWaitsForSignIn, signedOutAccount as signedOutOn } from "./signedOutAccount";

const THIS_MAC: EnvironmentEntry = {
  id: "local",
  name: "This Mac",
  kind: "local",
  connection: "connected",
};

/** A paired host that reported `auth` for claude, or nothing at all. */
const studio = (auth?: HostProvider["auth"]): EnvironmentEntry => ({
  id: "studio",
  name: "Studio",
  kind: "remote",
  connection: "connected",
  providers:
    auth === undefined
      ? undefined
      : [
          {
            id: "claude",
            label: "Claude Code",
            installed: true,
            version: "2.1.0",
            auth,
            loginCommand: "claude /login",
          },
        ],
});

/** On this Mac, as every case below but the paired-host ones asks. */
const signedOutAccount = (
  provider: string,
  accounts: ProviderAccount[] | undefined,
  auth: ProviderAuthStatus | undefined,
  picked?: string,
) => signedOutOn(THIS_MAC, provider, { accounts, auth }, picked);

const account = (
  id: string,
  status: ProviderAccount["status"] = "signed_in",
  active = false,
): ProviderAccount => ({
  provider: "claude",
  id,
  managed: id !== "default",
  active,
  status,
  detail: null,
});

describe("signedOutAccount", () => {
  it("names the active account when it is signed out", () => {
    const accounts = [account("default"), account("work", "signed_out", true)];
    expect(signedOutAccount("claude", accounts, "signed_in")).toEqual({
      accountId: "work",
      label: "Claude Code account work",
    });
  });

  it("says nothing while the active account is signed in", () => {
    const accounts = [account("default", "signed_out"), account("work", "signed_in", true)];
    expect(signedOutAccount("claude", accounts, "signed_out")).toBeNull();
  });

  it("goes by the account the workspace picked over the active one", () => {
    const accounts = [account("default", "signed_in", true), account("spare", "signed_out")];
    expect(signedOutAccount("claude", accounts, "signed_in", "spare")?.accountId).toBe("spare");
    expect(signedOutAccount("claude", accounts, "signed_in")).toBeNull();
  });

  it("signs the default login in under no account id", () => {
    const accounts = [account("default", "signed_out", true)];
    expect(signedOutAccount("claude", accounts, "signed_out")).toEqual({ label: "Claude Code" });
  });

  it("leaves an unknown probe to the launch", () => {
    const accounts = [account("default", "unknown", true)];
    expect(signedOutAccount("claude", accounts, "unknown")).toBeNull();
  });

  it("answers for the one login of a provider without accounts", () => {
    expect(signedOutAccount("cursor", undefined, "signed_out")).toEqual({ label: "Cursor Agent" });
    expect(signedOutAccount("cursor", undefined, "signed_in")).toBeNull();
    expect(signedOutAccount("cursor", undefined, undefined)).toBeNull();
  });

  it("goes by the provider's own probe until its accounts are listed", () => {
    expect(signedOutAccount("claude", undefined, "signed_out")).toEqual({ label: "Claude Code" });
  });

  it("warns about a revoked login once its probe says so", () => {
    // The host marks a login the vendor revoked, and the probe reads the
    // mark: that, not the usage read that met the refusal, raises the warning.
    const accounts = [account("default"), account("work", "signed_out", true)];
    expect(signedOutAccount("claude", accounts, "signed_in")?.accountId).toBe("work");
  });

  it("does not take a usage read with no login for a launch without one", () => {
    // A default account that launches on a key in the shell: signed in to the
    // probe and to the launch, with no stored login for the usage read to ask
    // with. That read coming back signed out says nothing about the launch.
    const accounts = [account("default", "signed_in", true)];
    const logins = {
      accounts,
      auth: "signed_in" as const,
      limits: {
        default: {
          limits: null,
          refresh: { status: "signed_out" as const, at: 1, next_allowed_at: null, failures: 0 },
        },
      },
    };
    expect(signedOutOn(THIS_MAC, "claude", logins)).toBeNull();
  });

  it("goes by a paired host's own answer, never by this Mac's logins", () => {
    const signedOutHere = {
      accounts: [account("default", "signed_out", true)],
      auth: "signed_out" as const,
    };
    const signedInHere = {
      accounts: [account("default", "signed_in", true)],
      auth: "signed_in" as const,
    };
    // Signed out here, signed in there: no warning about the host.
    expect(signedOutOn(studio("signed_in"), "claude", signedOutHere)).toBeNull();
    // Signed in here, signed out there: the host's login is the one owed.
    expect(signedOutOn(studio("signed_out"), "claude", signedInHere)).toEqual({
      label: "Claude Code",
    });
  });

  it("reads a paired host that said nothing as not known", () => {
    const signedOutHere = {
      accounts: [account("default", "signed_out", true)],
      auth: "signed_out" as const,
    };
    expect(signedOutOn(studio(), "claude", signedOutHere)).toBeNull();
    expect(signedOutOn(studio("unknown"), "claude", signedOutHere)).toBeNull();
    expect(signedOutOn(studio(null), "claude", signedOutHere)).toBeNull();
    // A provider the host did not list.
    expect(signedOutOn(studio("signed_out"), "codex", signedOutHere)).toBeNull();
  });

  it("names no account of this Mac's for a paired host", () => {
    const local = { accounts: [account("work", "signed_out", true)], auth: undefined };
    expect(signedOutOn(studio("signed_out"), "claude", local, "work")).toEqual({
      label: "Claude Code",
    });
  });
});

describe("launchWaitsForSignIn", () => {
  it("is the account providers, whose login the host reads before a launch", () => {
    expect(launchWaitsForSignIn("claude")).toBe(true);
    expect(launchWaitsForSignIn("codex")).toBe(true);
  });

  it("is no provider whose agent is started whatever its probe says", () => {
    for (const provider of ["opencode", "pi", "cursor", "antigravity"]) {
      expect(launchWaitsForSignIn(provider)).toBe(false);
    }
  });
});
