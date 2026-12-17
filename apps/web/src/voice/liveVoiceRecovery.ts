// Why a Live call failed or ended, what the person can do next, and when the client may reconnect by itself.
// Causes are codes; the panel turns them into copy. Raw host messages travel as detail only.
import type { LiveV2Status } from "@goat2/contracts-rs";

export type LiveVoiceErrorCause =
  | "setup_needed"
  | "mic_denied"
  | "mic_busy"
  | "host_offline"
  | "disconnected"
  | "limit"
  | "start_failed"
  | "transport_unavailable"
  | "revoked"
  | "not_allowed"
  | "host_outdated"
  | "provider_error"
  | "overloaded"
  | "scope_changed"
  | "remote_machine";

export type LiveVoiceRecoveryAction = "retry" | "reconnect" | "call_again" | "open_settings" | "close";

const ACTIONS: Readonly<Record<LiveVoiceErrorCause, readonly LiveVoiceRecoveryAction[]>> = {
  setup_needed: ["open_settings", "close"],
  mic_denied: ["retry", "open_settings", "close"],
  mic_busy: ["retry", "close"],
  host_offline: ["retry", "close"],
  disconnected: ["reconnect", "close"],
  limit: ["call_again", "close"],
  start_failed: ["retry", "close"],
  transport_unavailable: ["open_settings", "retry", "close"],
  revoked: ["close"],
  not_allowed: ["close"],
  host_outdated: ["close"],
  provider_error: ["retry", "close"],
  overloaded: ["retry", "close"],
  scope_changed: ["call_again", "close"],
  remote_machine: ["open_settings", "close"],
};

/** The first action is the primary one. */
export function liveVoiceRecoveryActions(cause: LiveVoiceErrorCause): readonly LiveVoiceRecoveryAction[] {
  return ACTIONS[cause];
}

/** A start that failed for a known reason. */
export class LiveVoiceStartError extends Error {
  override readonly name = "LiveVoiceStartError";
  readonly liveCause: LiveVoiceErrorCause;
  constructor(liveCause: LiveVoiceErrorCause, detail: string) {
    super(detail);
    this.liveCause = liveCause;
  }
}

export interface LiveVoiceFailure {
  readonly cause: LiveVoiceErrorCause;
  /** The raw message, shown under Details only. */
  readonly detail: string | null;
}

export function causeFromHttpStatus(status: number): LiveVoiceErrorCause {
  if (status === 401 || status === 403) return "not_allowed";
  if (status === 404 || status === 405 || status === 501) return "host_outdated";
  if (status === 429 || status === 503) return "overloaded";
  // 409 is the host's one microphone lock held by another capture, on both wires.
  if (status === 409) return "mic_busy";
  if (status === 412 || status === 424) return "transport_unavailable";
  return "start_failed";
}

/** Maps what the browser and the start path throw: getUserMedia names, fetch failures and coded start errors. */
export function failureFromStartError(err: unknown): LiveVoiceFailure {
  if (err instanceof LiveVoiceStartError) return { cause: err.liveCause, detail: err.message || null };
  const name = typeof err === "object" && err !== null && "name" in err ? String((err as { name: unknown }).name) : "";
  const detail = err instanceof Error ? err.message || null : typeof err === "string" ? err : null;
  if (name === "NotAllowedError" || name === "SecurityError") return { cause: "mic_denied", detail };
  if (name === "NotReadableError" || name === "AbortError") return { cause: "mic_busy", detail };
  if (name === "NotFoundError" || name === "OverconstrainedError") return { cause: "mic_busy", detail };
  if (name === "TypeError") return { cause: "host_offline", detail };
  return { cause: "start_failed", detail };
}

/** A v1 error event. The host's codes are free text; anything unknown is a provider error with details. */
export function causeFromV1ErrorCode(code: string): LiveVoiceErrorCause {
  if (code === "invalid_frame") return "start_failed";
  return "provider_error";
}

/** A v1 closed event always ends this session; the reason decides what the person is offered. */
export function causeFromV1ClosedReason(reason: string): LiveVoiceErrorCause {
  if (reason === "client_revoked") return "revoked";
  if (reason === "limit" || reason === "session_limit") return "limit";
  return "disconnected";
}

export function causeFromV2Status(status: LiveV2Status): LiveVoiceErrorCause {
  switch (status.code) {
    case "mic_denied":
    case "mic_busy":
    case "host_offline":
    case "transport_unavailable":
    case "revoked":
    case "limit":
    case "disconnected":
    case "start_failed":
    case "host_outdated":
    case "not_allowed":
    case "provider_error":
    case "scope_changed":
    case "overloaded":
      return status.code;
    case "invalid_frame":
      return "start_failed";
    case "user_end":
      return "disconnected";
  }
}

const TERMINAL_V2_CODES: ReadonlySet<LiveV2Status["code"]> = new Set(["revoked", "host_outdated", "limit", "user_end"]);

/**
 * Whether a v2 error frame ends the session for good. A closed frame always does, and that is how the host ends
 * a session. An error frame is the host's answer to one refused control (crates/goat2-host-speech
 * realtime/v2.rs drive, events.rs error): not_allowed for a control this session may not use, scope_changed for
 * one stamped with an old scope, both recoverable, and the session goes on. Those follow the frame's flag. A
 * revocation, an outdated host, a limit and an end are terminal whatever the flag says: the client must never
 * reconnect its way around them.
 */
export function isTerminalV2Status(status: LiveV2Status): boolean {
  return !status.recoverable || TERMINAL_V2_CODES.has(status.code);
}

export const LIVE_RECONNECT_WINDOW_MS = 8_000;
export const LIVE_MAX_AUTO_RECONNECTS = 1;

export interface LiveReconnectInput {
  /** A closed or error event, a revocation or the person's End already ended this session. */
  readonly terminal: boolean;
  readonly callActive: boolean;
  readonly attempts: number;
}

/**
 * The client reconnects by itself only after an unexpected socket loss, once per call, with the same target.
 * Earlier requests are never replayed: the new session starts clean and keeps only what is on screen.
 */
export function mayAutoReconnect(input: LiveReconnectInput): boolean {
  return !input.terminal && input.callActive && input.attempts < LIVE_MAX_AUTO_RECONNECTS;
}

/** The on-device route captures for at most this long; the panel warns before it ends. */
export const LIVE_CAPTURE_LIMIT_SECONDS = 300;
export const LIVE_LIMIT_WARNING_SECONDS = 30;

/** Whole seconds left before the limit, or null when there is none or the warning window has not started. */
export function liveLimitWarningSeconds(limitAtMs: number | null, nowMs: number): number | null {
  if (limitAtMs === null) return null;
  const left = Math.ceil((limitAtMs - nowMs) / 1_000);
  return left <= LIVE_LIMIT_WARNING_SECONDS ? Math.max(0, left) : null;
}
