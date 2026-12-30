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

/** The failure a status event leaves on its agent's record, as a patch to
 *  spread over it. One rule for every copy of the record a client keeps:
 *
 *  - any status but `error`: no failure, so its text and kind are cleared;
 *  - an `error` with its text: that text and the kind it came with, a kind
 *    of none included (the text of one failure never keeps the kind of
 *    another);
 *  - an `error` announced again without its text (a turn settled at rest):
 *    nothing, so the record keeps the failure it had. */
export function failurePatch(
  e: Pick<AgentStatusEvent, "status"> &
    Partial<Pick<AgentStatusEvent, "last_error" | "error_kind">>,
): Partial<Pick<AgentRecord, "last_error" | "error_kind">> {
  if (e.status !== "error") return { last_error: null, error_kind: null };
  if (e.last_error == null) return {};
  return { last_error: e.last_error, error_kind: e.error_kind ?? null };
}
