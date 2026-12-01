import { useAppStore } from "@/store";

/** The two things Fletch reports, each with its own switch, on the screen that
 *  discloses them: nothing is sent until the user leaves the welcome, so a box
 *  cleared here means that report never went out at all. The same two switches
 *  live in Settings › General afterwards. */
export function DataSharing() {
  const telemetryEnabled = useAppStore((s) => s.telemetryEnabled);
  const setTelemetryEnabled = useAppStore((s) => s.setTelemetryEnabled);
  const crashReportsEnabled = useAppStore((s) => s.crashReportsEnabled);
  const setCrashReportsEnabled = useAppStore((s) => s.setCrashReportsEnabled);
  const disabledByEnv = useAppStore((s) => s.reportingDisabledByEnv);

  return (
    <span className="ob-sharing">
      <Choice
        label="Send anonymous usage stats"
        checked={telemetryEnabled && !disabledByEnv}
        disabled={disabledByEnv}
        onChange={setTelemetryEnabled}
      />
      <Choice
        label="Send crash reports"
        checked={crashReportsEnabled && !disabledByEnv}
        disabled={disabledByEnv}
        onChange={setCrashReportsEnabled}
      />
      <span className="ob-sharing-note">
        {disabledByEnv
          ? "Both are off: DO_NOT_TRACK is set."
          : "Nothing is sent until you continue."}
      </span>
    </span>
  );
}

function Choice({
  label,
  checked,
  disabled,
  onChange,
}: {
  label: string;
  checked: boolean;
  disabled: boolean;
  onChange: (checked: boolean) => void;
}) {
  return (
    <label className="ob-sharing-choice">
      <input
        type="checkbox"
        checked={checked}
        disabled={disabled}
        onChange={(e) => onChange(e.target.checked)}
      />
      {label}
    </label>
  );
}
