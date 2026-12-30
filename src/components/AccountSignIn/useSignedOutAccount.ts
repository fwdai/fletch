import { useEffect, useMemo } from "react";
import { supportsAccounts } from "@/data/providerDetail";
import { useAppStore } from "@/store";
import { type SignedOutAccount, signedOutAccount } from "./signedOutAccount";

/** `signedOutAccount` for the account a workspace of `provider` would run
 *  under, re-read from the host as the surface mounts: the providers poll runs
 *  only in Settings, so the list here would otherwise be whatever boot or the
 *  last visit there left. */
export function useSignedOutAccount(
  provider: string,
  picked?: string | null,
): SignedOutAccount | null {
  const accounts = useAppStore((s) => s.providerAccounts[provider]);
  const auth = useAppStore((s) => s.providerAuth[provider]);
  const refreshAccounts = useAppStore((s) => s.refreshProviderAccounts);
  const refreshAuth = useAppStore((s) => s.refreshProviderAuth);

  useEffect(() => {
    void (supportsAccounts(provider) ? refreshAccounts() : refreshAuth());
  }, [provider, refreshAccounts, refreshAuth]);

  return useMemo(
    () => signedOutAccount(provider, accounts, auth, picked),
    [provider, accounts, auth, picked],
  );
}
