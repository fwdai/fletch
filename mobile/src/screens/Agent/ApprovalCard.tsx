import type { AgentRecord } from "@desktop/api";
import type { PublishApproval } from "@desktop/api/types/sandbox";
import { Icon } from "@desktop/components/Icon";
import { getPresenter } from "@desktop/components/Workspace/messages/presenters";
import { signInAsk } from "@desktop/helpers/signIn";
import type { ChatItem } from "../../adapters";
import { providerLabel } from "../../lib/agents";
import { ignore } from "../../lib/ignore";
import { useHostStore } from "../../store";

type ToolCall = Extract<ChatItem, { kind: "tool_call" }>;

/** The agent is genuinely suspended on a held `can_use_tool` prompt: answering
 *  returns the (possibly unchanged) input as the tool result and resumes the
 *  turn. `updatedInput` is the call's own input — the phone never rewrites what
 *  the agent asked to run. */
export function ApprovalCard({
  agentId,
  provider,
  toolUseId,
  call,
}: {
  agentId: string;
  provider: string;
  toolUseId: string;
  call: ToolCall | undefined;
}) {
  const answerToolUse = useHostStore((s) => s.answerToolUse);
  const answer = (behavior: "allow" | "deny") =>
    void answerToolUse(agentId, toolUseId, call?.input ?? {}, behavior).catch(ignore);
  return (
    <div className="appr rise">
      <div className="h">
        <Icon name="alert" size={16} />
        Approval needed
      </div>
      <div className="why">
        {providerLabel(provider)} wants to run {call ? call.name : "a tool"} outside the sandbox.
      </div>
      {call && <div className="cmd">{getPresenter(call.name).summary(call, null)}</div>}
      <div className="acts">
        <button type="button" className="btn ghost" onClick={() => answer("deny")}>
          Deny
        </button>
        <button type="button" className="btn primary" onClick={() => answer("allow")}>
          <Icon name="check" size={15} strokeWidth={2.2} />
          Allow once
        </button>
      </div>
      <div className="always">Answering resumes the turn on the host.</div>
    </div>
  );
}

/** A publish the host is holding for a human (`publish:approval-requested`,
 *  raised when the Mac's "Confirm before publishing" setting is on). The agent
 *  is blocked on it until someone answers or the host's wait lapses, so this is
 *  shown wherever the phone can reach it — including when it cannot be answered
 *  from here (an older host, or a device paired without `publish`), where
 *  saying so beats a silent stall. */
export function PublishApprovalCard({ request }: { request: PublishApproval }) {
  const answer = useHostStore((s) => s.answerPublishApproval);
  const canAnswer = useHostStore((s) => s.hostSupports("answer_publish_approval"));
  const decide = (approved: boolean) => void answer(request.id, approved).catch(ignore);
  return (
    <div className="appr rise">
      <div className="h">
        <Icon name="alert" size={16} />
        Approval needed
      </div>
      <div className="why">This agent wants to publish outside the sandbox.</div>
      <div className="cmd">{request.detail}</div>
      {canAnswer && (
        <div className="acts">
          <button type="button" className="btn ghost" onClick={() => decide(false)}>
            Deny
          </button>
          <button type="button" className="btn primary" onClick={() => decide(true)}>
            <Icon name="check" size={15} strokeWidth={2.2} />
            Approve
          </button>
        </div>
      )}
      <div className="always">
        {canAnswer
          ? "An unanswered publish is refused on the host."
          : "Answer it on your Mac — this device may not answer publish approvals."}
      </div>
    </div>
  );
}

/** The agent waits for its user to sign in (`signInAsk`), which is no
 *  failure. A sign-in a host runs is made on the computer that runs the
 *  agent, and the agent carries on when it lands: nothing to do from here. A
 *  credential set up by hand is seen by no host, so its card carries the
 *  host's instructions and the retry that says it is done. */
export function SignInCard({
  agent,
}: {
  agent: Pick<AgentRecord, "id" | "provider" | "account" | "last_error">;
}) {
  const resume = useHostStore((s) => s.resume);
  const ask = signInAsk(agent);
  return (
    <div className="appr rise">
      <div className="h">
        <Icon name="hand" size={16} />
        {ask.title}
      </div>
      <div className="why">
        {ask.automatic
          ? "Sign in on the computer running this agent and it carries on."
          : ask.detail}
      </div>
      {!ask.automatic && (
        <div className="acts">
          <button
            type="button"
            className="btn primary"
            onClick={() => void resume(agent.id).catch(ignore)}
          >
            <Icon name="refresh" size={15} />
            Try again
          </button>
        </div>
      )}
    </div>
  );
}

/** An errored run: `resume_agent` picks the session back up. */
export function ErrorCard({ agentId, message }: { agentId: string; message: string | null }) {
  const resume = useHostStore((s) => s.resume);
  return (
    <div className="appr err rise">
      <div className="h">
        <Icon name="alert" size={16} />
        Run paused
      </div>
      <div className="why">{message ?? "The agent stopped with an error."}</div>
      <div className="acts">
        <button
          type="button"
          className="btn primary"
          onClick={() => void resume(agentId).catch(ignore)}
        >
          <Icon name="refresh" size={15} />
          Resume
        </button>
      </div>
    </div>
  );
}
