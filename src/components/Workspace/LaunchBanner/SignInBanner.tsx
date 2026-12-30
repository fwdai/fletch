import type { AgentRecord } from "@/api";
import { SignInNotice } from "@/components/AccountSignIn";
import { PROVIDER_DETAIL } from "@/data/providerDetail";
import { type ProviderId, providerLabel } from "@/data/providers";
import { managedAccount, SIGN_IN_TO_CONTINUE, sessionExpired } from "@/helpers/signIn";
import { ResumeButton } from "./ResumeButton";

/** The agent's provider session is gone and the host could not renew it, so
 *  it waits for its user: said in a sentence, with the sign-in beside it.
 *  Nothing failed and nothing is lost. Once the sign-in lands the host starts
 *  the agent and hands it what the user sent meanwhile, so no click is owed
 *  after it (on a paired host, after the sign-in its notice names).
 *
 *  A provider with no sign-in command (pi, antigravity) takes a credential
 *  set up by hand, which no host sees happen: its notice is the host's own
 *  account of what is missing, and Try again is the way on. */
export function SignInBanner({ agent }: { agent: AgentRecord }) {
  const accountId = managedAccount(agent);
  if (PROVIDER_DETAIL[agent.provider as ProviderId]?.login) {
    return (
      <SignInNotice
        placement="workspace"
        provider={agent.provider}
        accountId={accountId}
        title={sessionExpired(agent)}
        detail={SIGN_IN_TO_CONTINUE}
      />
    );
  }
  return (
    <SignInNotice
      placement="workspace"
      provider={agent.provider}
      accountId={accountId}
      title={`${providerLabel(agent.provider)} needs a credential`}
      detail={manualSetup(agent)}
      actions={<ResumeButton agentId={agent.id} label="Try again" />}
    />
  );
}

/** What a provider with no sign-in command is missing, in the host's words,
 *  and how the agent gets going once it is supplied. */
export function manualSetup(agent: Pick<AgentRecord, "last_error">): string {
  const next = "Click Try again once that is set up, and the agent carries on.";
  return agent.last_error ? `${agent.last_error} ${next}` : next;
}
