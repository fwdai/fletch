import type { GhStatus } from "@/api";
import { Icon } from "@/components/Icon";
import { Button } from "@/components/ui/Button";
import { Spinner } from "@/components/ui/Spinner";
import type { GithubConnect } from "@/util/useGithubConnect";

/** The connect actions every GitHub gate offers. On a Mac whose GitHub CLI is
 *  signed in, its login comes first — one click, and it works in organizations
 *  that have to approve Fletch's own sign-in — with that sign-in beside it;
 *  otherwise the sign-in alone. Bare buttons: the caller owns the row or
 *  column they sit in, and `className` lands on the primary one. */
export function GithubConnectButtons({
  github,
  size,
  className,
}: {
  github: GithubConnect;
  size?: "md" | "sm" | "lg";
  className?: string;
}) {
  const { connect, connectCli, cliLogin, busy, error } = github;
  // Until the CLI has been asked there is no telling which action is primary.
  const disabled = busy || cliLogin === null;
  const label = (idle: string) =>
    busy ? (
      <>
        <Spinner /> Connecting…
      </>
    ) : (
      <>
        <Icon name="github" size={13} /> {idle}
      </>
    );

  if (cliLogin) {
    return (
      <>
        <Button
          variant="primary"
          size={size}
          className={className}
          disabled={disabled}
          onClick={() => void connectCli()}
        >
          {label("Use my GitHub CLI login")}
        </Button>
        <Button variant="outline" size={size} disabled={disabled} onClick={() => void connect()}>
          Sign in with GitHub
        </Button>
      </>
    );
  }
  return (
    <Button
      variant="primary"
      size={size}
      className={className}
      disabled={disabled}
      onClick={() => void connect()}
    >
      {label(error ? "Try again" : "Connect GitHub")}
    </Button>
  );
}

/** How a live connection reads, e.g. "Connected as octocat via GitHub CLI". */
export function githubConnectedLabel(status: GhStatus | null): string {
  const who = status?.login ? ` as ${status.login}` : "";
  return `Connected${who}${status?.source === "cli" ? " via GitHub CLI" : ""}`;
}
