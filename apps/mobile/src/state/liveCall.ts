import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { useSyncExternalStore } from "react";

export type LiveTarget = {
  readonly environmentId: EnvironmentId;
  readonly threadId: ThreadId;
  readonly title: string;
  readonly botId?: string;
};

export interface LiveCall {
  readonly target: LiveTarget;
  readonly expanded: boolean;
  readonly confirmed: boolean;
  readonly muted: boolean;
  readonly speaker: boolean;
}

let recordingDictation = false;
export function setDictating(active: boolean) {
  recordingDictation = active;
}
let call: LiveCall | null = null;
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
export function useLiveCall() {
  return useSyncExternalStore(subscribeLiveCall, currentLiveCall);
}
function publish(next: LiveCall | null) {
  if (call === next) return;
  call = next;
  for (const listener of listeners) listener();
}
export function changeLiveCall(patch: Partial<Omit<LiveCall, "target">>) {
  if (call) publish({ ...call, ...patch });
}
export function openLiveCall(target: LiveTarget) {
  if (recordingDictation) return;
  if (call) changeLiveCall({ expanded: true });
  else publish({ target, expanded: true, confirmed: false, muted: false, speaker: true });
}
// Focus can change in the middle of an utterance. Revoke the old session synchronously.
// A bot call stays with that bot, including when browsing an unrelated coding thread.
export function viewLiveThread(target: LiveTarget, eligible = true) {
  if (
    !call ||
    call.target.botId ||
    target.botId ||
    (call.target.threadId === target.threadId && call.target.environmentId === target.environmentId)
  )
    return;
  const sameHost = call.target.environmentId === target.environmentId;
  publish({ ...call, target, confirmed: call.confirmed && sameHost && eligible });
}
export function endLiveCall() {
  publish(null);
}
