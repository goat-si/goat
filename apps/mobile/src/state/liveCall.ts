import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useSyncExternalStore } from "react";

export type LiveTarget = {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly title: string;
  readonly botId?: string;
};

/** The names follow the shared Live state contract; "user" is "hearing you". */
export type LiveCallPhase =
  | "connecting"
  | "listening"
  | "user"
  | "thinking"
  | "working"
  | "speaking"
  | "interrupted"
  | "reconnecting"
  | "error";

export type LiveErrorCause =
  | "mic_denied"
  | "mic_busy"
  | "host_offline"
  | "disconnected"
  | "limit"
  | "start_failed"
  | "setup_needed"
  | "host_outdated"
  | "not_allowed";

export interface LiveCall {
  readonly target: LiveTarget;
  readonly expanded: boolean;
  readonly confirmed: boolean;
  /** A flag on the running call. Muting never ends the session. */
  readonly muted: boolean;
  readonly speaker: boolean;
  readonly phase?: LiveCallPhase;
  readonly errorCause?: LiveErrorCause;
  /** True until the first start decision: a known computer may skip the disclosure once. */
  readonly opening?: boolean;
  /** A seeded fixture drawn without a microphone, a host session or media. */
  readonly staged?: boolean;
  readonly startedAtMs?: number;
}

/** A finished call whose transcript stays readable until it is dismissed. It owns no microphone. */
export interface EndedLiveCall {
  readonly target: LiveTarget;
  readonly startedAtMs?: number;
  readonly endedAtMs: number;
}

let recordingDictation = false;
export function setDictating(active: boolean) {
  recordingDictation = active;
}
let call: LiveCall | null = null;
let ended: EndedLiveCall | null = null;
const listeners = new Set<() => void>();
export function subscribeLiveCall(listener: () => void) {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}
export function currentLiveCall() {
  return call;
}
export function currentEndedLiveCall() {
  return ended;
}
export function useLiveCall() {
  return useSyncExternalStore(subscribeLiveCall, currentLiveCall);
}
export function useEndedLiveCall() {
  return useSyncExternalStore(subscribeLiveCall, currentEndedLiveCall);
}
function publish(next: LiveCall | null, nextEnded: EndedLiveCall | null = ended) {
  if (call === next && ended === nextEnded) return;
  call = next;
  ended = nextEnded;
  for (const listener of listeners) listener();
}
export function changeLiveCall(patch: Partial<Omit<LiveCall, "target">>) {
  if (call) publish({ ...call, ...patch });
}
export function openLiveCall(target: LiveTarget) {
  if (recordingDictation) return;
  if (call) changeLiveCall({ expanded: true });
  else
    publish(
      { target, expanded: true, confirmed: false, muted: false, speaker: true, opening: true },
      null,
    );
}
/** The showcase fixture: the same surface with seeded content and no capture. */
export function openStagedLiveCall(target: LiveTarget, patch: Partial<Omit<LiveCall, "target">>) {
  publish(
    {
      target,
      expanded: true,
      confirmed: true,
      muted: false,
      speaker: true,
      phase: "speaking",
      ...patch,
      staged: true,
    },
    null,
  );
}
// Focus can change in the middle of an utterance. Revoke the old session synchronously.
// A bot call stays with that bot, including when browsing an unrelated coding thread.
export function viewLiveThread(target: LiveTarget, eligible = true) {
  if (
    !call ||
    call.staged ||
    call.target.botId ||
    target.botId ||
    (call.target.threadId === target.threadId && call.target.environmentId === target.environmentId)
  )
    return;
  const sameHost = call.target.environmentId === target.environmentId;
  const { errorCause: _cause, phase: _phase, ...rest } = call;
  const confirmed = call.confirmed && sameHost && eligible;
  // Stored consent applies to a fresh open only; a switch always needs its own start.
  publish({ ...rest, target, confirmed, opening: false, ...(confirmed && _phase ? { phase: _phase } : {}) });
}
/** keepTranscript leaves a read-only ended call; the microphone is released either way. */
export function endLiveCall(keepTranscript = false) {
  const last = call;
  publish(
    null,
    keepTranscript && last?.startedAtMs !== undefined && !last.staged
      ? { target: last.target, startedAtMs: last.startedAtMs, endedAtMs: Date.now() }
      : null,
  );
}
export function dismissEndedLiveCall() {
  publish(call, null);
}
