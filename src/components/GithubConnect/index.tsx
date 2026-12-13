import { useEffect, useRef } from "react";
import { Button } from "@/components/ui/Button";
import { DeviceCode } from "@/components/ui/DeviceCode";
import { Modal, ModalBody } from "@/components/ui/Modal";
import { Spinner } from "@/components/ui/Spinner";
import { useAppStore } from "@/store";
import { useGithubConnect } from "@/util/useGithubConnect";
import { GithubConnectButtons } from "./ConnectButtons";

/** App-level GitHub connect modal. Any "Connect GitHub" affordance opens it via
 *  `openGithubConnect()`, with the device code / any config error shown right
 *  here instead of behind a detour into Settings. Mounted once at the app
 *  root; renders nothing until opened. Closes itself on a successful
 *  connection. */
export function GithubConnectModal() {
  const open = useAppStore((s) => s.githubConnectOpen);
  return open ? <ConnectModal /> : null;
}

function ConnectModal() {
  const close = useAppStore((s) => s.closeGithubConnect);
  const github = useGithubConnect(close, "connect_gate");
  const { connect, cancel, cliLogin, device, error, busy } = github;

  // With no GitHub CLI login to offer there is nothing to choose between, so
  // the sign-in starts by itself: one click to begin. Once per open — the ref
  // also stops a dev-mode double-invoke from starting two attempts — and
  // `connect` is reached through a ref because its identity changes on every
  // `busy` transition, which must not re-run this.
  const connectRef = useRef(connect);
  connectRef.current = connect;
  const started = useRef(false);
  useEffect(() => {
    if (cliLogin !== false || started.current) return;
    started.current = true;
    void connectRef.current();
  }, [cliLogin]);

  const onClose = () => {
    cancel();
    close();
  };

  return (
    <Modal icon="github" title="Connect GitHub" onClose={onClose} size="sm" layer="overlay">
      <ModalBody center>
        {device ? (
          <>
            <div className="ghc-lede text-sm">
              Finish signing in in the browser tab that just opened, then enter this code:
            </div>
            <DeviceCode code={device.userCode} verificationUri={device.verificationUri} />
            <Button variant="outline" size="sm" onClick={onClose}>
              Cancel
            </Button>
          </>
        ) : error ? (
          <>
            <div className="ghc-title text-base">Couldn’t connect</div>
            <div className="modal-error text-sm">{error}</div>
            <div className="modal-actions">
              <GithubConnectButtons github={github} />
              <Button variant="outline" onClick={onClose}>
                Close
              </Button>
            </div>
          </>
        ) : cliLogin && !busy ? (
          <>
            <div className="ghc-lede text-sm">
              You’re signed in to the GitHub CLI on this Mac. Fletch can use that login to clone,
              push and open pull requests, or you can sign in separately.
            </div>
            <div className="modal-actions">
              <GithubConnectButtons github={github} />
            </div>
          </>
        ) : (
          <div className="ghc-lede flex-center text-sm">
            <Spinner size={14} />
            Connecting to GitHub…
          </div>
        )}
      </ModalBody>
    </Modal>
  );
}
