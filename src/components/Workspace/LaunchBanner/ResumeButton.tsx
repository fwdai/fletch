import { useState } from "react";
import { Icon } from "@/components/Icon";
import { Button } from "@/components/ui/Button";
import { useAppStore } from "@/store";

/** Launch the agent's process again on its own session. Guards against a
 *  double-click firing two concurrent resumes: the status stays `error` until
 *  the host's status event lands, so the banner (and this button) linger
 *  through that window. `resume` catches internally, so on success the banner
 *  unmounts and on failure the button re-enables. */
export function ResumeButton({ agentId, label = "Resume" }: { agentId: string; label?: string }) {
  const resume = useAppStore((s) => s.resume);
  const [resuming, setResuming] = useState(false);
  return (
    <Button
      variant="outline"
      size="sm"
      disabled={resuming}
      onClick={() => {
        setResuming(true);
        void resume(agentId).finally(() => setResuming(false));
      }}
    >
      <Icon name="play" size={12} />
      {resuming ? `${label}…` : label}
    </Button>
  );
}
