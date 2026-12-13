import { useCallback, useEffect, useState } from "react";
import type { GhStatus } from "@/api";
import { useEngine } from "@/api/engine";
import {
  GithubConnectButtons,
  githubConnectedLabel,
} from "@/components/GithubConnect/ConnectButtons";
import { Icon } from "@/components/Icon";
import { Button } from "@/components/ui/Button";
import { useAppStore } from "@/store";
import { type GithubConnect, useGithubConnect } from "@/util/useGithubConnect";
import { HostAccountNote } from "./HostAccountNote";

/** GitHub connection control for Settings → Account. Connecting adopts the
 *  GitHub CLI's login or runs the device flow inline (the same choice
 *  onboarding offers), and a live connection can be moved to the other of the
 *  two; disconnecting drops the connection and returns the app to local-only
 *  mode.
 *
 *  Both act on THIS Mac — connecting is local by construction — so
 *  the status beside them is read locally too, rather than from the store's
 *  `github`, which follows the scope's host. A host is signed in on the
 *  host; [`HostAccountNote`] says so. */
export function GithubConnection() {
  const { api } = useEngine();
  const [github, setGithub] = useState<GhStatus | null>(null);
  const disconnectGithub = useAppStore((s) => s.disconnectGithub);

  // Reflect the current connection on mount (and after a connect/disconnect
  // elsewhere) so the row isn't stale.
  const probe = useCallback(() => {
    void api
      .ghStatus()
      .then(setGithub)
      .catch(() => setGithub({ installed: true, authenticated: false, login: null }));
  }, [api]);
  const connection = useGithubConnect(probe);
  const { cancel, device, error } = connection;

  useEffect(probe, [probe]);

  if (device) {
    return (
      <div className="set-gh">
        <div className="set-gh-lede text-sm">Finish signing in in your browser, then enter:</div>
        <div className="set-gh-code text-2xl">{device.userCode}</div>
        <div className="set-gh-uri mono text-sm">{device.verificationUri}</div>
        <Button variant="outline" onClick={cancel}>
          Cancel
        </Button>
      </div>
    );
  }

  const connected = !!github?.authenticated;
  const viaCli = github?.source === "cli";

  return (
    <div className="set-gh">
      <div className="set-gh-row flex-center">
        <Icon name="github" size={16} />
        <span className="set-gh-status text-base">
          {connected
            ? githubConnectedLabel(github)
            : "Not connected. Local projects still work offline."}
        </span>
        {connected ? (
          <>
            <SwitchSource viaCli={viaCli} connection={connection} />
            <Button
              variant="outline"
              disabled={connection.busy}
              onClick={() => void disconnectGithub().then(probe)}
            >
              Disconnect
            </Button>
          </>
        ) : (
          <GithubConnectButtons github={connection} />
        )}
      </div>
      {error && <div className="set-gh-err text-sm">{error}</div>}
      {connected && (
        <div className="set-gh-hint text-sm">
          {viaCli
            ? "Fletch uses your GitHub CLI login to clone, push, and open pull requests on your behalf. Disconnecting leaves the CLI signed in."
            : "Fletch uses its own GitHub sign-in to clone, push, and open pull requests on your behalf."}
        </div>
      )}
      <HostAccountNote />
    </div>
  );
}

/** Move a live connection to the other source: from Fletch's own sign-in to
 *  the GitHub CLI's login when this Mac has one, or from the CLI's login to a
 *  sign-in. The connection in use stays until the other one has worked. */
function SwitchSource({ viaCli, connection }: { viaCli: boolean; connection: GithubConnect }) {
  const { connect, connectCli, cliLogin, busy } = connection;
  if (viaCli) {
    return (
      <Button variant="outline" disabled={busy} onClick={() => void connect()}>
        {busy ? "Starting sign-in…" : "Sign in with GitHub instead"}
      </Button>
    );
  }
  if (!cliLogin) return null;
  return (
    <Button variant="outline" disabled={busy} onClick={() => void connectCli()}>
      {busy ? "Switching…" : "Use my GitHub CLI login instead"}
    </Button>
  );
}
