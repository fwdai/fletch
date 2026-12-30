import { type ReactNode, useCallback, useState } from "react";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { ProviderLoginTerminal } from "@/components/SettingsScreen/ProviderLogin";
import {
  closeLogin,
  getLoginExit,
  loginKey,
} from "@/components/SettingsScreen/ProviderLogin/loginSessions";
import { Button } from "@/components/ui/Button";
import { PROVIDER_DETAIL, supportsAccounts } from "@/data/providerDetail";
import { type ProviderId, providerLabel } from "@/data/providers";
import { useAppStore } from "@/store";
import { hostSignInFix, useHostEntry } from "@/store/capabilities";

export type { LocalLogins, SignedOutAccount } from "./signedOutAccount";
export { signedOutAccount } from "./signedOutAccount";
export { useSignedOutAccount } from "./useSignedOutAccount";

interface Props {
  provider: string;
  /** The account to sign in; absent for the provider's own default login. */
  accountId?: string;
  title: string;
  /** What the sign-in is needed for, under the title. */
  detail?: ReactNode;
  /** Controls beside Sign in (a retry, say). */
  actions?: ReactNode;
  /** Where it sits, for its margins: under a workspace's header, or above
   *  the new-workspace composer. */
  placement: "workspace" | "draft";
}

/** A notice that a provider account has no usable login, with the sign-in
 *  itself: the same embedded terminal Settings › Providers runs, opened in
 *  place so the user never leaves what they were doing. Shared by every
 *  surface that can be stopped by a missing login (a workspace that could not
 *  start, the new-workspace composer).
 *
 *  A login is this Mac's to make only for this Mac's agents: a paired host's
 *  gets no button, and the host's own way to sign the provider in instead
 *  (`hostSignInFix`). A provider whose CLI has no sign-in command is sent to
 *  Settings, where its own instructions are. */
export function SignInNotice({ provider, accountId, title, detail, actions, placement }: Props) {
  const env = useHostEntry();
  const remote = env.kind === "remote";
  const refreshProviderAuth = useAppStore((s) => s.refreshProviderAuth);
  const refreshProviderLimits = useAppStore((s) => s.refreshProviderLimits);
  const openSettingsScreen = useAppStore((s) => s.openSettingsScreen);
  const [open, setOpen] = useState(false);
  const key = loginKey(provider, accountId);
  const command = PROVIDER_DETAIL[provider as ProviderId]?.login;

  const start = async () => {
    // A flow that ended earlier (here or in Settings) is not this sign-in:
    // forget it, so the terminal runs the command rather than replaying it.
    if (getLoginExit(key)) await closeLogin(key);
    setOpen(true);
  };
  // Re-probed on both endings: a user who closes the terminal after finishing
  // in the browser gets the same refresh as a clean exit. The vendor is asked
  // again too, since its refusal of the old login is one of the things a
  // warning goes by (`signedOutAccount`).
  const close = useCallback(() => {
    setOpen(false);
    void refreshProviderAuth();
    if (supportsAccounts(provider)) {
      void refreshProviderLimits(provider, accountId ?? DEFAULT_ACCOUNT_ID).catch(() => {});
    }
  }, [refreshProviderAuth, refreshProviderLimits, provider, accountId]);
  const finished = useCallback(() => {
    void closeLogin(key);
    close();
  }, [key, close]);

  return (
    <div className={`signin-notice in-${placement}`} role="alert">
      <div className="signin-notice-row flex-center">
        <div className="signin-notice-text">
          <span className="signin-notice-title">{title}</span>
          {detail && <span className="signin-notice-detail">{detail}</span>}
          {remote && <span className="signin-notice-detail">{hostSignInFix(env, provider)}</span>}
        </div>
        {actions}
        {!remote &&
          !open &&
          (command ? (
            <Button variant="primary" size="sm" onClick={() => void start()}>
              Sign in
            </Button>
          ) : (
            <Button variant="outline" size="sm" onClick={() => openSettingsScreen("providers")}>
              Providers settings
            </Button>
          ))}
      </div>
      {open && command && (
        <ProviderLoginTerminal
          providerId={provider as ProviderId}
          accountId={accountId}
          providerLabel={providerLabel(provider)}
          onClose={close}
          onFinished={finished}
        />
      )}
    </div>
  );
}
