import { describe, expect, it } from "vitest";
import type { ProviderAccount } from "@/api/types/providers";
import { signedOutAccount } from "./signedOutAccount";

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
});
