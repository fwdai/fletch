// Renderer-side product telemetry. One typed gate over the backend's
// `track_event` command, so every frontend event has a declared name and a
// declared property shape — the compiler is what stops an ad-hoc
// `track("thing", { repoPath })` from leaking a path into PostHog.
//
// Scope: the onboarding funnel and the activation-path moments only the
// frontend can see. Backend-observable events (`app_opened`, `app_heartbeat`,
// `agent_spawned`, `pr_opened`, `turn_completed`) are emitted from Rust and are
// not repeated here — one event, one emitter.
//
// Consent is enforced downstream in `telemetry::track` (Rust), so nothing here
// needs to check the opt-out flag — or whether a fresh install has got past
// the welcome screen's disclosure yet: events raised before that are held
// there and go out only once it has. Properties stay categorical — enums,
// counts, booleans; never paths, repo/branch names, prompts, or raw error
// strings.

import { localEngine } from "@/api/engine";
import type { ConnectFailureReason } from "./connectFailure";

/** The onboarding overlay's two screens (mirrors `Onboarding/index.tsx`). */
export type OnboardingStep = "welcome" | "preflight";

/** The pre-flight check's rows, each of which the user can decline (mirrors
 *  `Onboarding/Preflight/usePreflight.ts`). */
export type OnboardingCheck = "agents" | "git" | "github";

/** Where a GitHub connect was launched from. Lets us tell an onboarding
 *  sign-in (funnel drop-off) from a later one (a connect gate the user hit
 *  mid-task). */
export type ConnectSource = "onboarding_github" | "new_project" | "settings" | "connect_gate";

/** How a GitHub connect gets its token: Fletch's own device-flow sign-in, or
 *  the login the GitHub CLI on this Mac already has. */
export type ConnectMethod = "device" | "cli";

type ConnectAttempt = {
  source: ConnectSource;
  provider: string;
  method: ConnectMethod;
};

/** How a project entered the sidebar. */
export type ProjectAddMethod = "existing" | "clone" | "create";

/** Carried by every onboarding event. Onboarding is replayable from Settings ›
 *  Developer, and a replay by an existing user is not a new-user funnel — so
 *  every step of a PostHog funnel must be filtered on `first_run = true` for
 *  the drop-off numbers to mean anything.
 *
 *  Declared as a type alias, not an interface: only aliases get the implicit
 *  index signature that makes them assignable to the `Record<string, unknown>`
 *  the IPC boundary takes. */
type OnboardingCommon = {
  first_run: boolean;
};

/** Every renderer-emitted event, with its exact property shape. Adding an
 *  event means adding a line here first.
 *
 *  One event is deliberately not here: `feedback_submitted` (see
 *  `docs/feedback.md`). It goes through `api.submitFeedback`, because it must be
 *  awaited to report failure, must ignore the telemetry consent gate, and
 *  carries a screenshot — none of which `track`'s fire-and-forget contract
 *  covers. */
interface EventMap {
  // ── onboarding funnel ────────────────────────────────────────────────────
  /** A screen came on screen. The whole drop-off curve is derivable from this. */
  onboarding_step_viewed: OnboardingCommon & { step: OnboardingStep; index: number };
  /** A pre-flight row the user declined ("I'll install one later", "Not now")
   *  — the only way to pass a row that needs them. */
  onboarding_step_skipped: OnboardingCommon & { step: OnboardingCheck };
  /** The ✕ before "Open Fletch" — the "gave up here" signal. */
  onboarding_abandoned: OnboardingCommon & { step: OnboardingStep };
  /** What the pre-flight found on this machine, once per onboarding session,
   *  the moment the automatic checks have an answer — on whichever screen the
   *  user is. On a first run it is held with the rest until the welcome is
   *  left, so a machine whose owner quits there is never reported.
   *  The one event that says what people install Fletch onto: which agent
   *  CLIs they already have (by provider id), whether git was theirs, ours,
   *  or missing, and whether GitHub was already connected. `os`, `arch` and
   *  `app_version` ride along on every event from the backend. */
  environment_detected: OnboardingCommon & {
    /** Provider ids of the agent CLIs found on PATH, e.g. ["claude", "codex"]. */
    agents: string[];
    agents_detected: number;
    /** `system`: the user's own git; `portable`: the copy Fletch downloaded;
     *  `none`: neither usable at the time of the check. */
    git: "system" | "portable" | "none";
    /** Major.minor only, e.g. "2.47" — enough to spot an old git, bounded. */
    git_version: string | null;
    gh_connected: boolean;
  };
  /** "Open Fletch", with what the user actually finished with. The pre-flight
   *  never blocks, so the flags are the point. */
  onboarding_completed: OnboardingCommon & {
    git_ready: boolean;
    gh_connected: boolean;
    agents_detected: number;
  };

  // ── GitHub connect ───────────────────────────────────────────────────────
  // started + one terminal event, so the browser round-trip (the step most
  // likely to strand someone) has a measurable completion rate. `method` tells
  // that device flow from the GitHub CLI's login, which has no round-trip.
  // `reason` on a failure is a category (`connectFailure.ts`), never the
  // error text.
  github_connect_started: ConnectAttempt;
  github_connect_succeeded: ConnectAttempt;
  github_connect_failed: ConnectAttempt & { reason: ConnectFailureReason };
  github_connect_cancelled: ConnectAttempt;

  // ── portable git bootstrap ───────────────────────────────────────────────
  git_install_started: Record<string, never>;
  git_install_succeeded: Record<string, never>;
  git_install_failed: Record<string, never>;

  // ── one-click agent CLI install ──────────────────────────────────────────
  agent_cli_install_started: { provider: string };
  agent_cli_install_succeeded: { provider: string };
  agent_cli_install_failed: { provider: string };

  // ── activation ───────────────────────────────────────────────────────────
  /** A project landed in the sidebar. `first` marks the activation moment. */
  project_added: { method: ProjectAddMethod; first: boolean };
  /** The draft that opens on its own right after a project is added
   *  (`draftAfterProjectAdd`). `seeded` = the composer was prefilled with the
   *  suggested first task, which only the user's first project gets. */
  project_add_draft_opened: { seeded: boolean };
  /** That draft became a running agent. `kept_seed` = the prompt sent was the
   *  suggested task verbatim (always false when the draft was not seeded).
   *  Opened-without-spawned is the drop this pair exists to measure. */
  project_add_draft_spawned: { seeded: boolean; kept_seed: boolean };

  // ── feedback prompt ──────────────────────────────────────────────────────
  /** The one-time "we'd love your feedback" prompt came up (third distinct
   *  day the app was opened — see `FeedbackNudge`). */
  feedback_nudge_shown: Record<string, never>;
  /** How it was answered. `dismiss` covers the button, Escape and the scrim. */
  feedback_nudge_answered: { action: "call" | "email" | "dismiss" };
}

export type TrackedEvent = keyof EventMap;

/** Record a product event. Fire-and-forget: telemetry must never break a user
 *  flow, so a failed IPC is swallowed. */
export function track<E extends TrackedEvent>(event: E, props: EventMap[E]): void {
  void localEngine.api.trackEvent(event, props).catch(() => {});
}
