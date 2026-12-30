import type { AgentRecord } from "@/api";
import { ResumeButton } from "./ResumeButton";

/** The agent's process failed: the reason it gave, and a Resume. Sits under
 *  the header so the transcript leading up to the failure stays visible. */
export function CrashBanner({ agent }: { agent: AgentRecord }) {
  return (
    <div className="crash-banner flex-center" role="alert">
      <div className="crash-text">
        <span className="crash-title">Agent stopped unexpectedly</span>
        {agent.last_error && <span className="crash-detail">{agent.last_error}</span>}
      </div>
      <ResumeButton agentId={agent.id} />
    </div>
  );
}
