// Desktop chores: reveal a folder, open an editor on this machine, this
// client's telemetry and feedback. Local whatever environment is active.
import { invokeLocal } from "../invoke";
import type { DetectedEditor, OpenInEditorOutcome } from "../types/providers";

export const miscApi = {
  revealLogs: () => invokeLocal<void>("reveal_logs"),
  /** Editors installed on this machine, in picker order. */
  detectEditors: () => invokeLocal<DetectedEditor[]>("detect_editors"),
  /** Open an agent's checkout in the chosen editor. For a box checkout the
   *  editor connects over ssh; `setupConsent` lets Fletch add its `Include`
   *  line to the editor's ssh config and install the editor's remote
   *  extension, once the user has agreed. */
  openInEditor: (agentId: string, editorId: string, setupConsent = false) =>
    invokeLocal<OpenInEditorOutcome>("open_in_editor", { agentId, editorId, setupConsent }),
  // Anonymous usage telemetry. Persists the opt-out flag and toggles the live
  // pipeline (events themselves are emitted from the backend).
  setTelemetryEnabled: (enabled: boolean) =>
    invokeLocal<void>("set_telemetry_enabled", { enabled }),
  // Crash and error reports. Persists the opt-out flag and updates the gate
  // every reporter reads.
  setCrashReportsEnabled: (enabled: boolean) =>
    invokeLocal<void>("set_crash_reports_enabled", { enabled }),
  /** Whether `DO_NOT_TRACK` (or `FLETCH_DO_NOT_TRACK`) in the app's environment
   *  has turned usage analytics and crash reports off, whatever the switches
   *  say. */
  reportingDisabledByEnv: () => invokeLocal<boolean>("reporting_disabled_by_env"),
  // Keep this Mac awake while on external power. Persists the opt-out flag and
  // updates the live sleep assertion.
  setKeepAwakeOnPower: (enabled: boolean) =>
    invokeLocal<void>("set_keep_awake_on_power", { enabled }),
  /** A fresh install has left the welcome screen, which carries the
   *  data-sharing disclosure, with these two choices made on it. The backend
   *  stores both and only then releases the events it was holding and lets
   *  crash reports through, each subject to its choice; if it cannot store
   *  them it rejects and releases nothing. Idempotent. Call it through the
   *  store's `dataSharingDisclosed`, which keeps it in order with the
   *  switches. See `data_sharing_disclosed` (Rust). */
  dataSharingDisclosed: (choices: { usage: boolean; crashes: boolean }) =>
    invokeLocal<void>("data_sharing_disclosed", choices),
  // Raise a renderer-observed product event. Don't call this directly — go
  // through the typed `track()` in `@/util/track`, which is the gate that keeps
  // event names and property shapes honest.
  trackEvent: (event: string, props: Record<string, unknown>) =>
    invokeLocal<void>("track_event", { event, props }),
  /** Send one piece of user feedback (sidebar footer → feedback modal). Not a
   *  `trackEvent`: feedback is consent-independent, awaited, and carries a
   *  screenshot, so it has its own command. Rejects with a presentable message
   *  when the send fails, so the modal can offer its mailto fallback instead of
   *  faking success. See docs/feedback.md. */
  submitFeedback: (p: {
    message: string;
    contactEmail?: string | null;
    /** Base64 JPEG, already downscaled by `util/image.ts`. */
    screenshotBase64?: string | null;
    source?: string;
  }) => invokeLocal<void>("submit_feedback", p),
};
