import type { AgentRecord } from "@/api";
import { SignInNotice } from "@/components/AccountSignIn";
import { managedAccount, signInAsk } from "@/helpers/signIn";
import { ResumeButton } from "./ResumeButton";

/** The agent's provider session is gone and the host could not renew it, so
 *  it waits for its user: said in a sentence, with the sign-in beside it
 *  (`signInAsk`). Nothing failed and nothing is lost. Once the sign-in lands
 *  the host starts the agent and hands it what the user sent meanwhile, so
 *  no click is owed after it (on a paired host, after the sign-in its notice
 *  names). Where the host cannot see the credential arrive, Try again is the
 *  way on. */
export function SignInBanner({ agent }: { agent: AgentRecord }) {
  const ask = signInAsk(agent);
  return (
    <SignInNotice
      placement="workspace"
      provider={agent.provider}
      accountId={managedAccount(agent)}
      title={ask.title}
      detail={ask.detail}
      actions={ask.automatic ? undefined : <ResumeButton agentId={agent.id} label="Try again" />}
    />
  );
}
