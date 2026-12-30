import { type AgentRecord, SIGN_IN_ERROR } from "@/api";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { providerLabel } from "@/data/providers";

/** Whether the agent waits on its user to sign in: its provider session is
 *  gone and the host could not renew it by itself. The host reports that as
 *  an `error` of the sign-in kind, but nothing failed and nothing is lost:
 *  the agent carries on after the sign-in. Every surface asks this first and
 *  shows such an agent as one that needs its user, never as a broken one. */
export function needsSignIn(agent: Pick<AgentRecord, "status" | "error_kind">): boolean {
  return agent.status === "error" && agent.error_kind === SIGN_IN_ERROR;
}

/** The managed account the agent runs under; undefined for the provider's
 *  own login. */
export function managedAccount(agent: Pick<AgentRecord, "account">): string | undefined {
  return agent.account && agent.account !== DEFAULT_ACCOUNT_ID ? agent.account : undefined;
}

/** What an agent that needs a sign-in says to its user. */
export function sessionExpired(agent: Pick<AgentRecord, "provider" | "account">): string {
  const account = managedAccount(agent);
  const session = `${providerLabel(agent.provider)} session${account ? ` for ${account}` : ""}`;
  return `It looks like your ${session} has expired.`;
}

export const SIGN_IN_TO_CONTINUE = "Sign in to continue.";
