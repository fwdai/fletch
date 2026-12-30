import { SignInNotice, useSignedOutAccount } from "@/components/AccountSignIn";

/** Above the new-workspace composer while the account the workspace would run
 *  under is signed out: said before the first message rather than after it.
 *  Sending is not refused. The workspace is made, the message is held, and
 *  the agent starts with it once the account is signed in, from here or from
 *  the workspace's own notice. */
export function DraftSignInNotice({ provider, account }: { provider: string; account?: string }) {
  const signedOut = useSignedOutAccount(provider, account);
  if (!signedOut) return null;
  return (
    <SignInNotice
      placement="draft"
      provider={provider}
      accountId={signedOut.accountId}
      title={`${signedOut.label} is signed out`}
      detail="You can still send: the workspace is created and the agent starts on your message once you sign in."
    />
  );
}
