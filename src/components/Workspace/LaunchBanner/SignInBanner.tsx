import type { AgentRecord } from "@/api";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { SignInNotice } from "@/components/AccountSignIn";
import { providerLabel } from "@/data/providers";
import { ResumeButton } from "./ResumeButton";

/** The agent could not start because its provider account has no usable
 *  login. Nothing crashed, and a restart alone changes nothing: the way on is
 *  the sign-in, offered here. Once it lands the host starts the agent and
 *  delivers what the user sent it meanwhile, so no click is owed after it.
 *  The same holds on a paired host for the sign-in its notice names
 *  (`fletch-host provider login`, or that Mac's own Settings). Try again is
 *  for a login the host cannot see happen: the vendor's CLI run by hand. */
export function SignInBanner({ agent }: { agent: AgentRecord }) {
  const accountId =
    agent.account && agent.account !== DEFAULT_ACCOUNT_ID ? agent.account : undefined;
  const who = accountId
    ? `${providerLabel(agent.provider)} account ${accountId}`
    : providerLabel(agent.provider);
  return (
    <SignInNotice
      placement="workspace"
      provider={agent.provider}
      accountId={accountId}
      title={`${who} needs you to sign in`}
      detail="Nothing is lost: the agent starts, and takes any message you sent, as soon as you are signed in."
      actions={<ResumeButton agentId={agent.id} label="Try again" />}
    />
  );
}
