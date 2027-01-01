// Wire types for docs/remote-protocol.md. Kept free of any transport or React
// dependency so both the ws and mock hosts, and the tests, share one contract.

import type { Workspace } from "../api/types/agent";

export type ConnectionState = "disconnected" | "connecting" | "pairing" | "connected" | "error";

/** Client → host request frame. */
export interface RequestFrame {
  id: string;
  op: string;
  args: Record<string, unknown>;
}

/** Host → client response frame — exactly one per request, any order. */
export type ResponseFrame =
  | { id: string; ok: true; result: unknown }
  | { id: string; ok: false; error: string };

/** Host → client event frame — no id, never acknowledged. */
export interface EventFrame {
  event: string;
  payload: unknown;
}

export type HostFrame = ResponseFrame | EventFrame;

export const isEventFrame = (f: HostFrame): f is EventFrame =>
  typeof (f as EventFrame).event === "string";

export interface DeviceInfo {
  name: string;
  platform: string;
  appVersion: string;
}

export interface HostInfo {
  name: string;
  appVersion: string;
  os: string;
}

/** What the host says it answers (docs/remote-protocol.md, "Compatibility").
 *  The whole surface, not a delta: `ops` is every op name this host accepts,
 *  `events` its forwarded-event whitelist, `features` named behaviours that are
 *  neither. Gate on membership in these — never on `HostInfo.appVersion` or on
 *  `version`. */
export interface HostProtocol {
  version: number;
  ops: string[];
  events: string[];
  features: string[];
}

export interface PairResult {
  deviceId: string;
  host: HostInfo;
  /** The host's relay base URL, `null` when it has none. Absent from a host
   *  older than the field, which leaves the held relay alone — absent and
   *  `null` are different answers (docs/remote-protocol.md, `pair`). */
  relay?: string | null;
  /** Absent from a host older than the field; see `hostSupports`. */
  protocol?: HostProtocol;
}

export interface HelloResult {
  host: HostInfo;
  workspace: Workspace | null;
  /** As on `PairResult`. */
  relay?: string | null;
  protocol?: HostProtocol;
}

/** What a host that sends no `protocol` answers: the 41 dispatcher ops plus
 *  `register_push`, the surface every v2 host has had since before the field
 *  existed. Frozen — a host that gained an op since then reports it itself. */
export const V2_DEFAULT_OPS: readonly string[] = [
  "get_workspace",
  "allocate_draft_name",
  "spawn_agent",
  "send_user_message",
  "answer_tool_use",
  "stop_agent",
  "resume_agent",
  "archive_agent",
  "set_agent_model",
  "set_agent_effort",
  "read_session_records",
  "read_user_turns",
  "sync_session",
  "get_git_state",
  "get_all_shortstats",
  "list_checkout_tree",
  "read_checkout_file",
  "get_file_diff",
  "commit_agent",
  "push_agent",
  "create_pr",
  "get_pr_state",
  "get_pr_checks",
  "get_pr_live",
  "list_repo_branches",
  "repo_default_branch",
  "discover_supported_models",
  "list_dir",
  "add_workspace_repo",
  "clone_repo",
  "gh_status",
  "gh_repo_list",
  "dictation_status",
  "dictation_begin",
  "dictation_audio",
  "dictation_end",
  "dictation_cancel",
  "attachment_begin",
  "attachment_chunk",
  "attachment_end",
  "attachment_cancel",
  "register_push",
];

/** One provider CLI on a host, as `host_providers` answers it (see
 *  docs/remote-protocol.md, "Which providers a host can run").
 *
 *  An agent runs on the machine it spawns on, so this — not this Mac's probe —
 *  is what decides whether a remote environment can offer a provider. `auth` is
 *  null for a CLI that is not installed (there is no login state to report
 *  about a binary that is not there) and `"unknown"` when the host's probe
 *  could not tell, which is not a claim: never block on it. */
export interface HostProvider {
  id: string;
  label: string;
  installed: boolean;
  version: string | null;
  auth: "signed_in" | "signed_out" | "unknown" | null;
  /** The vendor's own sign-in command, or null for a provider that
   *  authenticates out of band. Its *absence* is what the client reads: a
   *  provider with no login command cannot be fixed with
   *  `fletch-host provider login`. */
  loginCommand: string | null;
}

/** Whether the connected host answers `op`. A host that reported a `protocol`
 *  is taken at its word; one that reported none is an older host, which answers
 *  exactly the v2 default set. */
export function hostSupports(protocol: HostProtocol | null | undefined, op: string): boolean {
  return protocol ? protocol.ops.includes(op) : V2_DEFAULT_OPS.includes(op);
}

/** Whether the connected host has the named behaviour (`protocol.features`):
 *  something an op it already answers does now and did not always do. A host
 *  that reported no `protocol` is from before every feature. */
export function hostHasFeature(
  protocol: HostProtocol | null | undefined,
  feature: string,
): boolean {
  return protocol?.features.includes(feature) ?? false;
}

/** Where and how to reach a host. `pairingToken` present = `pair`, otherwise
 *  `hello`; the device's credential is its Noise static key, held in Rust, so
 *  there is nothing token-shaped here for a saved host. */
export interface HostTarget {
  host: string;
  port: number;
  /** The host's public key, base64url — its identity. Present from a QR or a
   *  pairing link, absent for hand-typed entry until the first connection
   *  pins the key it meets. */
  hostKey?: string;
  /** Relay base URL, e.g. `wss://relay.fletch.sh` — the fallback path when the
   *  LAN address cannot be reached. Comes from `relay=` in the pairing link,
   *  then from every handshake's `relay`; absent means LAN only. */
  relay?: string;
  /** Display name from the pairing URL, before `hello` reports the real one. */
  name?: string;
  pairingToken?: string;
  /** Pair by asking and being accepted on the Mac, with no code: `pair_request`
   *  then `pair_confirm` (docs/remote-protocol.md, "Confirmed pairing"). */
  confirm?: boolean;
}

/** Which path a connection took. The protocol is identical on both, so nothing
 *  above the transport branches on this — it is reported, not acted on. */
export type Via = "lan" | "relay";

/** Auth-related close codes the host uses instead of error responses. */
export const CLOSE_BAD_FIRST_FRAME = 4001;
export const CLOSE_UNAUTHENTICATED = 4003;
export const CLOSE_REMOTE_DISABLED = 4004;

/** Codes the *relay* closes a device link with (docs/remote-protocol.md,
 *  "Relay" and "Errors"). None of them says the credential is gone, so all are
 *  retryable on the normal backoff — they are conditions that clear on their
 *  own: the Mac comes back, a device slot frees up, the rate window passes. */
export const CLOSE_HOST_OFFLINE = 4404;
export const CLOSE_TOO_MANY_DEVICES = 4429;
export const CLOSE_RELAY_THROTTLED = 1008;
export const CLOSE_FRAME_TOO_LARGE = 1009;
/** The host moved its listener to another port. Retryable: over the relay the
 *  next attempt simply succeeds; on the LAN it keeps dialling the old port. */
export const CLOSE_LISTENER_RESTARTING = 1012;

/** What a close means to the person holding the device. No protocol words:
 *  the code is the detail, and nothing the user can do depends on it. */
export const CLOSE_REASONS: Record<number, string> = {
  [CLOSE_BAD_FIRST_FRAME]: "Couldn't connect to your Mac.",
  [CLOSE_UNAUTHENTICATED]: "This device is not paired with the host any more",
  [CLOSE_REMOTE_DISABLED]: "Remote access is switched off on the host",
  [CLOSE_HOST_OFFLINE]: "Your Mac is offline",
  [CLOSE_TOO_MANY_DEVICES]: "This Mac already has its 8 remote devices connected",
  [CLOSE_RELAY_THROTTLED]: "Too many requests at once. Reconnecting…",
  [CLOSE_FRAME_TOO_LARGE]: "That was too large to send.",
  [CLOSE_LISTENER_RESTARTING]: "Your Mac is restarting remote access",
};

/** What a `4003` means when it ends a pairing by code. The host refuses a code
 *  that is wrong or expired with the same close as a device it no longer
 *  knows, but this device was never paired by it: the code is what failed. */
export const PAIRING_CODE_REFUSED =
  "That pairing code didn't work. It may be wrong or expired. Generate a new one on the host.";

/** What a host with nobody at its screen answers `pair_request` with
 *  (docs/remote-protocol.md, "Confirmed pairing"). Matched exactly: it is the
 *  signal to pair with the code instead. The host's copy is
 *  `confirm::NO_CONFIRMER`, pinned by a test there. */
export const NO_CONFIRMER_ERROR =
  "This host can't confirm a pairing on its screen. Enter the code it shows instead.";

/** A close no entry above explains: a dropped network, a missed ping. */
export const CONNECTION_LOST = "Lost the connection to your Mac";

/** The marker the Rust transport puts in front of a pinned-key mismatch. It
 *  is not retryable: the host's identity, not the network, is wrong. */
export const HOST_KEY_MISMATCH = "host-key-mismatch";

export const HOST_KEY_MISMATCH_REASON =
  "This is not the Mac you paired with — its identity key has changed. Pair again to trust it.";

export const DEFAULT_PORT = 47285;

/** Largest frame the host accepts (close code 1009 above it). */
export const MAX_FRAME_BYTES = 4 * 1024 * 1024;

/** How far the attempt in flight has got. `connecting` is the moment before
 *  the first candidate; `lan` and `relay` name the one being dialled, and the
 *  rest are the frames after the socket opens.
 *
 *  Reported because the waits here are long and silent: a phone off the Mac's
 *  network still dials the LAN address first and has to wait out
 *  `LAN_OPEN_TIMEOUT_MS` before the relay is tried, and the workspace that
 *  follows a `pair` crosses the relay too. A screen with nothing but a state
 *  name cannot tell any of that apart from a hang. */
export type PairStep =
  | "connecting"
  | "lan"
  | "relay"
  | "registering"
  | "requesting"
  | "confirming"
  | "greeting"
  | "workspace";

export interface CallOptions {
  /** How long to wait for the answer, in ms; absent or 0 waits for ever. For
   *  reads only (`READ_TIMEOUT_MS` is the usual value): the host keeps running
   *  a request the client gave up on, and keeps its in-flight slot taken until
   *  it answers, so a mutation must never be abandoned by a timer. */
  timeoutMs?: number;
}

export type EventHandler = (payload: unknown) => void;
export type StateHandler = (state: ConnectionState, error?: string) => void;
export type StepHandler = (step: PairStep) => void;
export type CodeHandler = (code: string) => void;

export interface RemoteClient {
  /** Open a connection and complete `pair` or `hello`. Rejects if the
   *  handshake fails; reconnects on its own afterwards. */
  connect(target: HostTarget): Promise<HelloResult>;
  /** Re-run the handshake against the target the client already holds. */
  reconnect(): Promise<HelloResult>;
  /** Stop and forget the target — used when unpairing. */
  disconnect(): void;
  call<T>(op: string, args?: Record<string, unknown>, opts?: CallOptions): Promise<T>;
  /** Subscribe to one host event name. Returns an unsubscribe function. */
  on(event: string, cb: EventHandler): () => void;
  /** Subscribe to connection-state changes; fires immediately with current. */
  onState(cb: StateHandler): () => void;
  /** Subscribe to the progress of the attempt in flight. Unlike `onState` it
   *  does not fire on subscribe: there is no current step between attempts. */
  onStep(cb: StepHandler): () => void;
  /** The six digits of a confirmed pairing, once both nonces are in: what to
   *  show while the Mac decides. Fires once per such attempt. */
  onConfirmCode(cb: CodeHandler): () => void;
  /** Fires with the workspace snapshot after every successful handshake,
   *  including reconnects. */
  onSnapshot(cb: (result: HelloResult) => void): () => void;
  readonly state: ConnectionState;
  /** True while a retry is scheduled after a failure. False in `error` means
   *  the failure is one only the user can clear (unpaired, a changed host
   *  key) — the difference between "reconnecting" and "stuck". */
  readonly retrying: boolean;
  readonly host: HostInfo | null;
  /** The connected host's capability descriptor, or null when it sent none (an
   *  older host) or nothing is connected. Read through `hostSupports`. */
  readonly protocol: HostProtocol | null;
  /** The host key in use: the one the target carried, or the one pinned on
   *  first contact. */
  readonly hostKey: string | null;
  /** Which candidate the live connection is on, or null when not connected. */
  readonly via: Via | null;
  /** Where the client is pointed, with any spent pairing token stripped and
   *  the host key it authenticated pinned in. */
  readonly target: Readonly<HostTarget> | null;
  pair(token: string, device: DeviceInfo): Promise<PairResult>;
  hello(client: DeviceInfo): Promise<HelloResult>;
}
