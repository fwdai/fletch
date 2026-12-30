import { useEffect, useMemo } from "react";
import { supportsAccounts } from "@/data/providerDetail";
import { useAppStore } from "@/store";
import { useHostEntry } from "@/store/capabilities";
import { type SignedOutAccount, signedOutAccount } from "./signedOutAccount";

/** `signedOutAccount` for the account a workspace of `provider` would run
 *  under on the host this surface is scoped to. This Mac's logins are re-read
 *  as the surface mounts: the providers poll runs only in Settings, so the
 *  list here would otherwise be whatever boot or the last visit there left.
 *  A paired host's are what it reported; this Mac's are not asked. */
export function useSignedOutAccount(
  provider: string,
  picked?: string | null,
): SignedOutAccount | null {
  const env = useHostEntry();
  const accounts = useAppStore((s) => s.providerAccounts[provider]);
  const auth = useAppStore((s) => s.providerAuth[provider]);
  const refreshAccounts = useAppStore((s) => s.refreshProviderAccounts);
  const refreshAuth = useAppStore((s) => s.refreshProviderAuth);
  const local = env.kind === "local";

  useEffect(() => {
    if (!local) return;
    void (supportsAccounts(provider) ? refreshAccounts() : refreshAuth());
  }, [local, provider, refreshAccounts, refreshAuth]);

  return useMemo(
    () => signedOutAccount(env, provider, { accounts, auth }, picked),
    [env, provider, accounts, auth, picked],
  );
}
