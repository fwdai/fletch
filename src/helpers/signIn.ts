import { type AgentRecord, type AgentStatusEvent, SIGN_IN_ERROR } from "@/api";
import { DEFAULT_ACCOUNT_ID } from "@/api/types/providers";
import { PROVIDER_DETAIL } from "@/data/providerDetail";
import { type ProviderId, providerLabel } from "@/data/providers";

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

/** What an agent that needs a sign-in asks of its user, for every surface
 *  that says it (the desktop banner, the phone's card).
 *
 *  A provider with a sign-in command is signed in by a flow a host runs and
 *  sees end, so the host starts the agent again by itself: `automatic`. A
 *  provider without one (pi, antigravity) takes a credential set up by hand,
 *  which no host sees happen: the ask is the host's own account of what is
 *  missing, and the user says when it is done (Try again). */
export interface SignInAsk {
  title: string;
  detail: string;
  automatic: boolean;
}

export function signInAsk(
  agent: Pick<AgentRecord, "provider" | "account" | "last_error">,
): SignInAsk {
  if (PROVIDER_DETAIL[agent.provider as ProviderId]?.login) {
    return { title: sessionExpired(agent), detail: SIGN_IN_TO_CONTINUE, automatic: true };
  }
  const next = "Try again once that is set up, and the agent carries on.";
  return {
    title: `${providerLabel(agent.provider)} needs a credential`,
    detail: agent.last_error ? `${agent.last_error} ${next}` : next,
    automatic: false,
  };
}

/** The `error_kind` a status event leaves on its agent's record, as a patch
 *  to spread over it: the event's kind with an `error`, none with any other
 *  status. An `error` re-announced without its kind (a turn settled at rest)
 *  patches nothing, so the record keeps the kind it had. One rule for every
 *  copy of the record a client keeps. */
export function errorKindPatch(
  e: Pick<AgentStatusEvent, "status" | "error_kind">,
): Pick<AgentRecord, "error_kind"> | Record<string, never> {
  if (e.status !== "error") return { error_kind: null };
  return e.error_kind == null ? {} : { error_kind: e.error_kind };
}
