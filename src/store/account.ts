import type { GhStatus, GitIdentity, LinearStatus } from "@/api";
import { type AccountProfile, getAccount, saveAccountProfile, toProfile } from "@/storage/accounts";
import type { SliceCreator } from "./types";

export interface AccountSlice {
  /** Local account profile, loaded on init. `null` until the row is read. */
  account: AccountProfile | null;
  /** This Mac's global git identity, read once on init: what the account
   *  surfaces show when the profile is empty (see `util/identity.ts`).
   *  `null` until read, or when git could not answer. */
  gitIdentity: GitIdentity | null;
  /** Anonymous usage telemetry consent. Opt-out: defaults on. */
  telemetryEnabled: boolean;
  /** Crash and error report consent. Opt-out: defaults on. Mirrors the
   *  backend-owned `crash_reports_enabled` setting. */
  crashReportsEnabled: boolean;
  /** `DO_NOT_TRACK` is set in the app's environment: neither of the two above
   *  is in effect, whatever it says. Read once on init. */
  reportingDisabledByEnv: boolean;
  /** Keep this Mac awake while on external power, so the phone can reach it.
   *  Opt-out: defaults on. Mirrors the backend-owned `keep_awake_on_power`. */
  keepAwakeOnPower: boolean;
  /** Code-indexing (codegraph) consent. Opt-out: defaults on. */
  codeIndexingEnabled: boolean;
  /** The project context layer's developer gate (host-owned, opt-in). */
  contextLayerEnabled: boolean;
  /** Local (Whisper) dictation engine chosen over the platform recognizer.
   *  Opt-in: defaults off, since it costs a model download. */
  dictationEngineEnabled: boolean;
  /** Dictation ends itself after a pause. Opt-out: defaults on. Mirrors the
   *  backend-owned `dictation_auto_stop` setting. */
  dictationAutoStop: boolean;
  /** The host's GitHub connection (a host key, ./hostState): null until the
   *  first probe, then the live status. `authenticated` gates push/PR/clone
   *  affordances, and those act where the checkout is — so on a paired host
   *  this is the host's login, not this Mac's. Settings › Account shows this
   *  Mac's own, which it probes for itself (`api.ghStatus`). */
  github: GhStatus | null;
  /** Linear connection: null until the first probe. `authenticated` gates
   *  Linear issue affordances (inbox rows, composer picker, team picker).
   *  Always this Mac's: the key is in this machine's keychain and no `linear_*`
   *  op is on the wire. */
  linear: LinearStatus | null;

  saveAccount: (patch: Pick<AccountProfile, "firstName" | "lastName" | "email">) => Promise<void>;
  /** Re-read the local account row into the store — e.g. after an OAuth
   *  sign-in writes the provider profile to SQLite. */
  refreshAccount: () => Promise<void>;
  /** Re-probe the GitHub connection into `github` (after sign-in/disconnect,
   *  and once on init). */
  refreshGithub: () => Promise<void>;
  /** Drop the stored GitHub token and return to local-only mode. */
  disconnectGithub: () => Promise<void>;
  /** Re-probe the Linear connection into `linear` (after connect/disconnect,
   *  and once on init). */
  refreshLinear: () => Promise<void>;
  setTelemetryEnabled: (enabled: boolean) => void;
  setCrashReportsEnabled: (enabled: boolean) => void;
  /** A fresh install has left the welcome screen, which carries the
   *  data-sharing disclosure and its two switches: hand the backend the two
   *  choices as they stand, which it stores and acts on in one step before
   *  releasing anything it was holding. Resolves `true` once it has stored
   *  them, `false` if it could not — in which case nothing was released, and
   *  the caller must not record onboarding as complete. */
  dataSharingDisclosed: () => Promise<boolean>;
  setKeepAwakeOnPower: (enabled: boolean) => void;
  setCodeIndexingEnabled: (enabled: boolean) => void;
  setContextLayerEnabled: (enabled: boolean) => void;
  /** Resolves `true` once the choice is persisted; `false` (with the store
   *  reverted) if the backend rejected it. */
  setDictationEngineEnabled: (enabled: boolean) => Promise<boolean>;
  setDictationAutoStop: (enabled: boolean) => void;
}

export const createAccountSlice: SliceCreator<AccountSlice> = (set, get, { api }) => {
  // The two consent switches and the disclosure reach the backend one at a
  // time, each only once the one before it has been answered. Sent side by
  // side their order there is not guaranteed, and the order is the meaning: an
  // "on" that overtook a later "off" would leave reporting on, and a stale
  // switch landing after the disclosure would undo the choices it carried.
  //
  // A write the backend refused is reported, never passed over in silence: the
  // switch on screen would otherwise claim a choice that is not in effect.
  let consentWrites: Promise<unknown> = Promise.resolve();
  /** Resolves whether the backend accepted the write. */
  const inOrder = (write: () => Promise<void>): Promise<boolean> => {
    const accepted = consentWrites.then(write).then(
      () => true,
      (e) => {
        set({ lastError: `Couldn't save your data-sharing choice: ${e}` });
        return false;
      },
    );
    consentWrites = accepted;
    return accepted;
  };
  return {
    account: null,
    gitIdentity: null,
    telemetryEnabled: true,
    crashReportsEnabled: true,
    reportingDisabledByEnv: false,
    keepAwakeOnPower: true,
    codeIndexingEnabled: true,
    contextLayerEnabled: false,
    dictationEngineEnabled: false,
    dictationAutoStop: true,
    github: null,
    linear: null,

    saveAccount: async (patch) => {
      const current = get().account;
      if (!current) return;
      try {
        await saveAccountProfile(current.id, patch);
        set({ account: { ...current, ...patch } });
      } catch (e) {
        set({ lastError: String(e) });
      }
    },
    refreshAccount: async () => {
      try {
        const row = await getAccount();
        if (row) set({ account: toProfile(row) });
      } catch (e) {
        set({ lastError: String(e) });
      }
    },
    refreshGithub: async () => {
      // `github` is this host's own answer (`ghStatusActive` is routed), so it
      // lands in this host's state whichever host is on screen by then.
      const status = await api
        .ghStatusActive()
        // A failed probe means we can't confirm a connection — treat as
        // not-connected so gated UI shows "connect" rather than a spinner.
        .catch(() => ({ installed: true, authenticated: false, login: null }));
      set({ github: status });
    },
    refreshLinear: async () => {
      try {
        set({ linear: await api.linearStatus() });
      } catch {
        // A failed probe means we can't confirm a connection — treat as
        // not-connected so gated UI shows "connect" rather than a spinner.
        set({ linear: { authenticated: false, user: null } });
      }
    },
    disconnectGithub: async () => {
      try {
        await api.githubDisconnect();
        // Re-probe rather than assume: the token this cleared is this Mac's, and
        // `github` is this host's answer — on a paired host it is unchanged by
        // the disconnect, and writing "not connected" there would shut gates the
        // host can still pass. A failed write leaves the token stored, and the
        // probe reports that too.
        await get().refreshGithub();
      } catch (e) {
        set({ lastError: String(e) });
      }
    },
    setTelemetryEnabled: (enabled) => {
      set({ telemetryEnabled: enabled });
      // The backend command persists the `telemetry_enabled` setting AND toggles
      // the live pipeline, so we don't also call setSetting here.
      void inOrder(() => api.setTelemetryEnabled(enabled));
    },
    setCrashReportsEnabled: (enabled) => {
      set({ crashReportsEnabled: enabled });
      void inOrder(() => api.setCrashReportsEnabled(enabled));
    },
    dataSharingDisclosed: () => {
      // The choices as they stand at this moment — the click that left the
      // welcome screen — and not whatever an earlier write managed to store:
      // the backend applies these itself, so a switch write that failed on
      // the way cannot leave it releasing what the user declined.
      const choices = {
        usage: get().telemetryEnabled,
        crashes: get().crashReportsEnabled,
      };
      return inOrder(() => api.dataSharingDisclosed(choices));
    },
    setKeepAwakeOnPower: (enabled) => {
      set({ keepAwakeOnPower: enabled });
      // The backend command persists `keep_awake_on_power` and updates the live
      // sleep assertion, so no setSetting here.
      void api.setKeepAwakeOnPower(enabled);
    },
    setCodeIndexingEnabled: (enabled) => {
      set({ codeIndexingEnabled: enabled });
      // The backend command persists `code_indexing_enabled` and (when enabling)
      // warms the index in the background, so we don't also call setSetting here.
      void api.setCodeIndexingEnabled(enabled);
    },
    setContextLayerEnabled: (enabled) => {
      set({ contextLayerEnabled: enabled });
      // Host-owned: the backend command persists `context_layer_enabled`.
      void api.setContextLayerEnabled(enabled);
    },
    setDictationEngineEnabled: async (enabled) => {
      const previous = get().dictationEngineEnabled;
      set({ dictationEngineEnabled: enabled });
      // The backend command persists `dictation_engine` and (when enabling)
      // downloads the model in the background, so we don't also call setSetting.
      // Optimistic, but not blindly: a failed write puts the toggle back, since
      // this one gates a half-gigabyte download and a delete.
      try {
        await api.setDictationEngine(enabled);
        return true;
      } catch {
        set({ dictationEngineEnabled: previous });
        return false;
      }
    },
    setDictationAutoStop: (enabled) => {
      set({ dictationAutoStop: enabled });
      // The backend command persists `dictation_auto_stop` and updates the
      // silence monitor's mirror, so no setSetting here.
      void api.setDictationAutoStop(enabled);
    },
  };
};
