import {
  launchWaitsForSignIn,
  SignInNotice,
  useSignedOutAccount,
} from "@/components/AccountSignIn";
import { useHostEntry } from "@/store/capabilities";

/** Above the new-workspace composer while the account the workspace would run
 *  under is signed out, on the machine it would run on: said before the first
 *  message rather than after it. On this Mac sending is not refused. For a
 *  provider whose login the host reads before it launches
 *  (`launchWaitsForSignIn`) the workspace is made, the message is held, and
 *  the agent starts with it once the account is signed in, from here or from
 *  the workspace's own notice. Any other provider's agent is started as it
 *  is, so the notice says to sign in first and promises nothing. A paired
 *  host's provider is signed in on the host, and the composer's own
 *  availability rule holds the send until it is. */
/** What sending anyway leads to, on this Mac. */
export function draftDetail(provider: string): string {
  return launchWaitsForSignIn(provider)
    ? "You can still send: the workspace is created and the agent starts on your message once you sign in."
    : "Sign in before you send: an agent started without a login can fail on its first message.";
}

export function DraftSignInNotice({ provider, account }: { provider: string; account?: string }) {
  const env = useHostEntry();
  const signedOut = useSignedOutAccount(provider, account);
  if (!signedOut) return null;
  const local = env.kind === "local";
  return (
    <SignInNotice
      placement="draft"
      provider={provider}
      accountId={signedOut.accountId}
      title={`${signedOut.label} is signed out${local ? "" : ` on ${env.name}`}`}
      detail={local ? draftDetail(provider) : undefined}
    />
  );
}
