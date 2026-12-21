import type { OrchestrationV2ShellSnapshot } from "@goat2/contracts";
import * as DateTime from "effect/DateTime";

type ShellThread = OrchestrationV2ShellSnapshot["threads"][number];

const hotShellThreadHashCache = new WeakMap<ShellThread, number>();

export function hotShellThreadIsRunning(thread: ShellThread): boolean {
  return (
    thread.activeRunId !== null ||
    thread.status === "running" ||
    thread.activityRunStatus === "running" ||
    thread.activityRunStatus === "starting" ||
    thread.activityRunStatus === "preparing"
  );
}

export function fnv1aMixInt(hash: number, value: number): number {
  let next = hash ^ (value & 0xff);
  next = Math.imul(next, 0x01000193);
  next ^= (value >>> 8) & 0xff;
  next = Math.imul(next, 0x01000193);
  next ^= (value >>> 16) & 0xff;
  next = Math.imul(next, 0x01000193);
  next ^= (value >>> 24) & 0xff;
  return Math.imul(next, 0x01000193) >>> 0;
}

function fnv1aMixString(hash: number, value: string): number {
  let next = hash;
  for (let i = 0; i < value.length; i += 1) {
    next ^= value.charCodeAt(i);
    next = Math.imul(next, 0x01000193);
  }
  return (next ^ 0x1f) >>> 0;
}

/**
 * WeakMap-cached 32-bit FNV-1a trigger hash per thread shell so `hotShellPersistenceTriggerAtom`
 * never allocates 9,639 strings or a 1-2 MB joined trigger string on every 250ms shell delta.
 */
export function hotShellThreadTriggerHash(thread: ShellThread): number {
  const cached = hotShellThreadHashCache.get(thread);
  if (cached !== undefined) return cached;
  const isRunning = hotShellThreadIsRunning(thread);
  const isWaiting =
    thread.pendingRuntimeRequest !== null ||
    thread.hasActionableProposedPlan ||
    thread.activityRunStatus === "waiting";
  // Ignore streaming-only fields (`updatedAt`, `itemCount`, `visibleItemCount`,
  // `latestVisibleMessage`, `snapshotSequence`) while a thread is actively running so active
  // runs never trigger synchronous SQLite writes on the JS thread during streaming.
  let hash = 0x811c9dc5;
  hash = fnv1aMixString(hash, String(thread.id));
  hash = fnv1aMixString(hash, thread.title);
  hash = fnv1aMixInt(hash, (isRunning ? 1 : 0) | (isWaiting ? 2 : 0) | (thread.pinnedAt ? 4 : 0));
  if (thread.settledOverride) hash = fnv1aMixString(hash, thread.settledOverride);
  if (thread.lastVisitedAt) {
    const visitedMs = DateTime.toEpochMillis(thread.lastVisitedAt);
    hash = fnv1aMixInt(hash, visitedMs | 0);
    hash = fnv1aMixInt(hash, Math.floor(visitedMs / 0x100000000));
  }
  if (!isRunning) {
    const updatedMs = DateTime.toEpochMillis(thread.updatedAt);
    hash = fnv1aMixInt(hash, updatedMs | 0);
    hash = fnv1aMixInt(hash, Math.floor(updatedMs / 0x100000000));
  }
  hotShellThreadHashCache.set(thread, hash);
  return hash;
}
