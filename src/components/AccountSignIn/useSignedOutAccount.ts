import { useEffect, useMemo } from "react";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { supportsAccounts } from "@/data/providerDetail";
import { useAppStore } from "@/store";
import { useHostEntry } from "@/store/capabilities";
import { type SignedOutAccount, signedOutAccount } from "./signedOutAccount";

/** `signedOutAccount` for the account a workspace of `provider` would run
 *  under on the host this surface is scoped to. This Mac's logins are re-read
 *  as the surface mounts: the providers poll runs only in Settings, so the
 *  list here would otherwise be whatever boot or the last visit there left.
 *  A paired host's are what it reported; this Mac's are not asked.
 *
 *  An account warned about only because the vendor refused its login at the
 *  last usage read is asked about again, once per mount: a sign-in made
 *  anywhere since (Settings, a terminal) then clears the warning, where the
 *  stored answer would keep it up. */
export function useSignedOutAccount(
  provider: string,
  picked?: string | null,
): SignedOutAccount | null {
  const env = useHostEntry();
  const accounts = useAppStore((s) => s.providerAccounts[provider]);
  const auth = useAppStore((s) => s.providerAuth[provider]);
  const limits = useAppStore((s) => s.providerLimits[provider]);
  const refreshAccounts = useAppStore((s) => s.refreshProviderAccounts);
  const refreshAuth = useAppStore((s) => s.refreshProviderAuth);
  const refreshLimits = useAppStore((s) => s.refreshProviderLimits);
  const local = env.kind === "local";

  useEffect(() => {
    if (!local) return;
    void (supportsAccounts(provider) ? refreshAccounts() : refreshAuth());
  }, [local, provider, refreshAccounts, refreshAuth]);

  const signedOut = useMemo(
    () => signedOutAccount(env, provider, { accounts, auth, limits }, picked),
    [env, provider, accounts, auth, limits, picked],
  );

  const account = signedOut?.accountId ?? DEFAULT_ACCOUNT_ID;
  const recheck = local && signedOut !== null && supportsAccounts(provider);
  useEffect(() => {
    // A failed read keeps the stored answer, and the warning with it.
    if (recheck) void refreshLimits(provider, account).catch(() => {});
  }, [recheck, provider, account, refreshLimits]);

  return signedOut;
}
