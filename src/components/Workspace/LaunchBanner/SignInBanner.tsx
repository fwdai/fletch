import type { AgentRecord } from "@/api";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { SignInNotice } from "@/components/AccountSignIn";
import { PROVIDER_DETAIL } from "@/data/providerDetail";
import { type ProviderId, providerLabel } from "@/data/providers";
import { ResumeButton } from "./ResumeButton";

/** What gets the agent going again, under the notice's title.
 *
 *  A provider with a sign-in command is signed in by a flow a host runs (the
 *  terminal here, `fletch-host provider login`, a paired Mac's Settings), and
 *  the host that ran it starts the agent when it ends: no click is owed.
 *
 *  A provider without one (pi, antigravity) takes a credential set up by
 *  hand, which no host sees happen. Its notice is the host's own account of
 *  what is missing and how to supply it, and Try again is the way on. */
export function signInDetail(agent: AgentRecord): string {
  if (PROVIDER_DETAIL[agent.provider as ProviderId]?.login) {
    return "Nothing is lost: the agent starts, and takes any message you sent, as soon as you are signed in.";
  }
  const next =
    "Nothing is lost: click Try again once that is set up, and the agent starts with any message you sent.";
  return agent.last_error ? `${agent.last_error} ${next}` : next;
}

/** The agent could not start because its provider account has no usable
 *  login. Nothing crashed, and a restart alone changes nothing: the way on is
 *  the sign-in, offered here, and what follows it is said under the title
 *  (`signInDetail`). Try again is also for a login the host cannot see
 *  happen: the vendor's CLI run by hand. */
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
      detail={signInDetail(agent)}
      actions={<ResumeButton agentId={agent.id} label="Try again" />}
    />
  );
}
