import { open as openExternal } from "@tauri-apps/plugin-shell";
import { useCallback, useEffect, useRef, useState } from "react";
import { localTransport, type UnlistenFn } from "@/api/transport";
import { getOrCreateAccount, linkOAuthAccount, type OAuthProfile } from "@/storage/accounts";
import { useAppStore } from "@/store";
import { connectFailureReason } from "./connectFailure";
import { type ConnectMethod, type ConnectSource, track } from "./track";

/** Info shown while a device-flow sign-in is pending: the user code to enter
 *  at the provider's verification page (opened automatically in the browser). */
export interface DeviceInfo {
  provider: string;
  userCode: string;
  verificationUri: string;
}

const PROVIDER = "github";

/** Drives a GitHub connect end to end, shared by the onboarding GitHub step,
 *  the New Project GitHub gate, the app-level connect modal and Settings.
 *
 *  There are two ways in. `connectCli` adopts the login the GitHub CLI on this
 *  Mac already has: no browser, and no approval from an organization that
 *  restricts OAuth apps. `connect` is Fletch's own device-flow sign-in, for a
 *  Mac with no such login. `cliLogin` says whether the first is on offer, and
 *  `GithubConnectButtons` renders the choice.
 *
 *  Either way the hook owns the mechanics — emit the code, open the browser,
 *  poll, then persist the profile and refresh the account + GitHub connection
 *  — leaving each caller to render `device`/`error`/`busy` however it likes
 *  and pass an `onConnected` for its own follow-up (e.g. re-running the
 *  onboarding checks).
 *
 *  Late results from a superseded/cancelled attempt are dropped via a
 *  monotonic run id: the backend keeps polling until the code expires, but its
 *  outcome no longer touches the UI or the store.
 *
 *  Telemetry lives here rather than at the call sites so every entry point is
 *  measured identically; `source` is the only thing a caller supplies, and it
 *  separates an onboarding sign-in (funnel drop-off) from one the user hit
 *  mid-task. The device flow sends the user to a browser to paste a code —
 *  the likeliest place to strand someone — so started/succeeded/failed/
 *  cancelled are all reported, and a failure carries a category saying why. */
export function useGithubConnect(onConnected?: () => void, source: ConnectSource = "settings") {
  const refreshAccount = useAppStore((s) => s.refreshAccount);
  const refreshGithub = useAppStore((s) => s.refreshGithub);

  const [device, setDevice] = useState<DeviceInfo | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** Whether the GitHub CLI on this Mac is signed in; null until asked. */
  const [cliLogin, setCliLogin] = useState<boolean | null>(null);
  const runRef = useRef(0);
  const methodRef = useRef<ConnectMethod>("device");
  const mounted = useRef(true);
  const onConnectedRef = useRef(onConnected);
  onConnectedRef.current = onConnected;

  const probeCli = useCallback(async () => {
    const available = await localTransport
      .call<boolean>("gh_cli_login_available")
      // A probe that cannot run offers nothing: the sign-in is still there.
      .catch(() => false);
    if (mounted.current) setCliLogin(available);
  }, []);

  // On mount, and again whenever the window comes back: `gh auth login` and
  // `gh auth logout` happen in a terminal, so that is when the answer changes.
  useEffect(() => {
    mounted.current = true;
    void probeCli();
    const onFocus = () => void probeCli();
    window.addEventListener("focus", onFocus);
    return () => {
      mounted.current = false;
      window.removeEventListener("focus", onFocus);
    };
  }, [probeCli]);

  const run = useCallback(
    async (method: ConnectMethod) => {
      if (busy) return;
      const runId = ++runRef.current;
      const stale = () => runRef.current !== runId;
      methodRef.current = method;
      setBusy(true);
      setError(null);
      setDevice(null);
      const attempt = { source, provider: PROVIDER, method };
      track("github_connect_started", attempt);
      // Default no-op so `finally` can always call it; the subscribe lives
      // inside the try so an IPC failure surfaces as an error instead of
      // throwing.
      let unlisten: UnlistenFn = () => {};
      try {
        let profile: OAuthProfile;
        if (method === "cli") {
          profile = await localTransport.call<OAuthProfile>("github_connect_cli");
        } else {
          unlisten = await localTransport.on<{
            provider: string;
            user_code: string;
            verification_uri: string;
          }>("oauth:device-code", (code) => {
            if (stale()) return;
            setDevice({
              provider: code.provider,
              userCode: code.user_code,
              verificationUri: code.verification_uri,
            });
            void openExternal(code.verification_uri).catch(() => {});
          });
          profile = await localTransport.call<OAuthProfile>("oauth_device_login", {
            provider: PROVIDER,
          });
        }
        if (stale()) return;
        const account = await getOrCreateAccount();
        await linkOAuthAccount(account.id, profile);
        await refreshAccount();
        // The connect also granted repo access; reflect the connection so
        // gated affordances unlock immediately.
        await refreshGithub();
        if (stale()) return;
        setBusy(false);
        setDevice(null);
        track("github_connect_succeeded", attempt);
        onConnectedRef.current?.();
      } catch (err) {
        if (stale()) return;
        const message = String(err);
        setError(message);
        setBusy(false);
        // Categorical only — the raw error can carry a URL or account handle.
        track("github_connect_failed", { ...attempt, reason: connectFailureReason(message) });
        // The login it was offered on may be gone: stop offering a dead one.
        if (method === "cli") void probeCli();
      } finally {
        unlisten();
      }
    },
    [busy, probeCli, refreshAccount, refreshGithub, source],
  );

  const connect = useCallback(() => run("device"), [run]);
  const connectCli = useCallback(() => run("cli"), [run]);

  /** Abandon the current attempt: invalidate its run id and clear UI state.
   *  The backend poll runs on until the code expires but is ignored. */
  const cancel = useCallback(() => {
    runRef.current++;
    // Guarded on `busy` so only a live attempt counts as abandoned: the error
    // branch clears `busy` first, and its Cancel button is a dismissal (already
    // reported as `github_connect_failed`), not a second outcome.
    if (busy) {
      track("github_connect_cancelled", { source, provider: PROVIDER, method: methodRef.current });
    }
    setDevice(null);
    setError(null);
    setBusy(false);
  }, [busy, source]);

  return { connect, connectCli, cliLogin, cancel, device, error, busy };
}

export type GithubConnect = ReturnType<typeof useGithubConnect>;
