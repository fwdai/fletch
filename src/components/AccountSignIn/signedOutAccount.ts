import {
  type AccountLimits,
  DEFAULT_ACCOUNT_ID,
  type ProviderAccount,
  type ProviderAuthStatus,
} from "@/api/types/providers";
import { accountLabel, activeAccountId, listedAccountId } from "@/data/providerAccounts";
import { supportsAccounts } from "@/data/providerDetail";
import { providerLabel } from "@/data/providers";
import type { EnvironmentEntry } from "@/store/environments";

/** An account a workspace would run under that has no usable login. */
export interface SignedOutAccount {
  /** The account to sign in, as the sign-in flow takes it: absent for the
   *  CLI's own default login. */
  accountId?: string;
  /** What to call it: the account's name, or the provider's for its default
   *  login. */
  label: string;
}

/** This Mac's own reading of its logins: the listed accounts of a provider,
 *  its one probe, and what the vendor last answered each account's usage
 *  read with. Says nothing about any other machine. */
export interface LocalLogins {
  accounts: ProviderAccount[] | undefined;
  auth: ProviderAuthStatus | undefined;
  /** By account id. The probe only looks at what is stored, so a login the
   *  vendor has since refused still probes as signed in; the usage read is
   *  the one place that refusal shows before a launch meets it. */
  limits?: Record<string, AccountLimits>;
}

/** The account a workspace of `provider` started on `env` would run under,
 *  when the machine it would run on says that account is signed out. Null
 *  while it is signed in, or not known either way (not listed yet, an
 *  `unknown` probe, a host that reported nothing): the launch has the last
 *  word, and a wrong warning would send the user after a login they already
 *  have.
 *
 *  Which machine decides which facts count, as in the composer's
 *  availability rule. This Mac: `local`, by account, `picked` if the
 *  workspace names one, else the active account in Settings; a provider
 *  without accounts answers for its one login. An account is signed out when
 *  its probe says so, or when the vendor refused its login at the last usage
 *  read, until a later read succeeds (`useSignedOutAccount` asks again). A paired host: its own
 *  `host_providers` answer and nothing else. It reports one login per
 *  provider, so no account is named, and this Mac's logins have no say. */
export function signedOutAccount(
  env: EnvironmentEntry,
  provider: string,
  local: LocalLogins,
  picked?: string | null,
): SignedOutAccount | null {
  if (env.kind === "remote") {
    const row = env.providers?.find((p) => p.id === provider);
    return row?.auth === "signed_out" ? { label: providerLabel(provider) } : null;
  }
  const { accounts, auth, limits } = local;
  if (!supportsAccounts(provider) || !accounts?.length) {
    return auth === "signed_out" ? { label: providerLabel(provider) } : null;
  }
  const id = picked ? listedAccountId(accounts, picked) : activeAccountId(accounts);
  const account = accounts.find((a) => a.id === id);
  if (!account) return null;
  const refused = limits?.[account.id]?.refresh?.status === "signed_out";
  if (account.status !== "signed_out" && !refused) return null;
  const managed = account.managed && account.id !== DEFAULT_ACCOUNT_ID;
  return managed
    ? {
        accountId: account.id,
        label: `${providerLabel(provider)} account ${accountLabel(account)}`,
      }
    : { label: providerLabel(provider) };
}
