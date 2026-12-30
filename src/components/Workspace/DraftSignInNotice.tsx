import { SignInNotice, useSignedOutAccount } from "@/components/AccountSignIn";
import { useHostEntry } from "@/store/capabilities";

/** Above the new-workspace composer while the account the workspace would run
 *  under is signed out, on the machine it would run on: said before the first
 *  message rather than after it. On this Mac sending is not refused. The
 *  workspace is made, the message is held, and the agent starts with it once
 *  the account is signed in, from here or from the workspace's own notice. A
 *  paired host's provider is signed in on the host, and the composer's own
 *  availability rule holds the send until it is. */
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
      detail={
        local
          ? "You can still send: the workspace is created and the agent starts on your message once you sign in."
          : undefined
      }
    />
  );
}
