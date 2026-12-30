// @vitest-environment happy-dom
// The sign-in terminal belongs to the login the user asked for. A notice that
// moves to another provider or account while it is open must not start that
// one's login: mounting the terminal is what runs the command.

import { describe, expect, it, vi } from "vitest";
import { fireEvent, render, screen } from "@/test/render";
import { SignInNotice } from ".";

vi.mock("@/components/SettingsScreen/ProviderLogin", () => ({
  ProviderLoginTerminal: ({
    providerId,
    accountId,
  }: {
    providerId: string;
    accountId?: string;
  }) => <div data-testid="login-terminal">{`${providerId}:${accountId ?? "default"}`}</div>,
}));

const notice = (provider: string, accountId?: string) => (
  <SignInNotice
    placement="draft"
    provider={provider}
    accountId={accountId}
    title={`${provider} is signed out`}
  />
);

const terminal = () => screen.queryByTestId("login-terminal")?.textContent ?? null;

describe("SignInNotice", () => {
  it("runs a login only for the provider whose Sign in was clicked", async () => {
    const { rerender } = render(notice("claude"));
    expect(terminal()).toBeNull();

    fireEvent.click(screen.getByText("Sign in"));
    expect(await screen.findByTestId("login-terminal")).toBeTruthy();
    expect(terminal()).toBe("claude:default");

    // The draft switches provider with the terminal open: nothing is running
    // for the new one, and its own Sign in is offered.
    rerender(notice("codex"));
    expect(terminal()).toBeNull();
    expect(screen.getByText("Sign in")).toBeTruthy();

    // Back on the first, its flow is still the one the user started.
    rerender(notice("claude"));
    expect(terminal()).toBe("claude:default");
  });

  it("does not carry an open terminal over to another account", async () => {
    const { rerender } = render(notice("claude"));
    fireEvent.click(screen.getByText("Sign in"));
    await screen.findByTestId("login-terminal");

    // The account list arrived and the notice now names a managed account.
    rerender(notice("claude", "work"));
    expect(terminal()).toBeNull();
  });
});
