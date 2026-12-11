import type { EnvironmentId } from "@goat2/contracts";
import * as Cause from "effect/Cause";
import { AsyncResult } from "effect/reactivity";

import type { Goat2LiveViewSurface } from "./liveViewStatus";

export interface LiveViewControlQueueRequest {
  readonly threadId: string;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId?: string;
}

export interface PendingReleaseTarget {
  readonly environmentId: EnvironmentId;
  readonly threadId: string;
  readonly surface: Goat2LiveViewSurface;
  readonly tabId: string | null;
}

export interface LiveViewQueueActionResult {
  readonly ok: boolean;
  readonly errorMessage?: string;
}

export type ReleaseCommandFn<TState> = (input: {
  readonly environmentId: EnvironmentId;
  readonly input: LiveViewControlQueueRequest;
}) => Promise<AsyncResult.AsyncResult<TState | null, unknown>>;

interface UnresolvedReleaseEntry {
  readonly target: PendingReleaseTarget;
  readonly errorMessage: string;
}

const UNRESOLVED_RELEASE_BASE_DELAY_MS = 250;
const UNRESOLVED_RELEASE_MAX_DELAY_MS = 5_000;
const UNRESOLVED_RELEASE_MAX_BACKOFF_EXP = 5;

/**
 * Module-level per-(environment, thread, surface) FIFO serialization queue and lifecycle-independent
 * unresolved-release reconciler.
 * - Ensures a late-settling takeControl + stale auto-release, or a departing cleanup release,
 *   ALWAYS completes on the host BEFORE a subsequent takeControl on the same thread+surface runs.
 * - Preserves any failed release (stale take, cleanup, revocation, or explicit release) in
 *   `unresolvedReleasesByQueue`, immediately notifies mounted views on that thread+surface
 *   (including a newly switched tab whose effect mounted before the old tab's delayed cleanup settled
 *   or a surviving floating card), and persistently reconciles with capped exponential backoff
 *   (`250ms -> 500ms -> 1s -> 2s -> 4s -> 5s`) until the host confirms release or the connection
 *   closes (`control === null` / disconnect error), even with zero future user interaction.
 */
const targetControlQueues = new Map<string, Promise<void>>();
const unresolvedReleasesByQueue = new Map<string, Map<string, UnresolvedReleaseEntry>>();
const unresolvedReleaseTimers = new Map<string, ReturnType<typeof setTimeout>>();
const unresolvedReleaseAttempts = new Map<string, number>();
const unresolvedReleaseFnByQueue = new Map<string, ReleaseCommandFn<unknown>>();
const unresolvedReleaseListeners = new Map<string, Set<(errorMessage: string | null) => void>>();

export function formatLiveViewActionError(cause: Cause.Cause<unknown>, fallback: string): string {
  const err = Cause.squash(cause);
  return err instanceof Error && err.message.trim().length > 0 ? err.message.trim() : fallback;
}

/**
 * Strictly checks for structured transport session closure (`Goat2WireClosedError` or
 * explicit `disconnected` code/reason). Never infers disconnect from free-text substrings
 * or from `not_available` / `unsupported` / `remote_unsupported` command errors.
 */
export function isLiveViewSessionClosedError(error: unknown): boolean {
  if (typeof error !== "object" || error === null) return false;
  const rec = error as {
    readonly _tag?: unknown;
    readonly code?: unknown;
    readonly reason?: unknown;
  };
  return (
    rec._tag === "Goat2WireClosedError" ||
    rec.code === "disconnected" ||
    rec.reason === "disconnected"
  );
}

export function isLiveViewSessionClosedCause(cause: Cause.Cause<unknown>): boolean {
  return isLiveViewSessionClosedError(Cause.squash(cause));
}

export function getUnresolvedReleaseError(queueKey: string): string | null {
  const bucket = unresolvedReleasesByQueue.get(queueKey);
  if (!bucket || bucket.size === 0) return null;
  for (const entry of bucket.values()) {
    return entry.errorMessage;
  }
  return null;
}

function notifyUnresolvedReleaseListeners(queueKey: string): void {
  const listeners = unresolvedReleaseListeners.get(queueKey);
  if (!listeners || listeners.size === 0) return;
  const message = getUnresolvedReleaseError(queueKey);
  for (const listener of listeners) {
    listener(message);
  }
}

export function subscribeUnresolvedReleaseError(
  queueKey: string,
  listener: (errorMessage: string | null) => void,
): () => void {
  let set = unresolvedReleaseListeners.get(queueKey);
  if (!set) {
    set = new Set();
    unresolvedReleaseListeners.set(queueKey, set);
  }
  set.add(listener);
  return () => {
    set.delete(listener);
    if (set.size === 0) {
      unresolvedReleaseListeners.delete(queueKey);
    }
  };
}

function cancelUnresolvedReleaseTimer(queueKey: string): void {
  const timer = unresolvedReleaseTimers.get(queueKey);
  if (timer !== undefined) {
    clearTimeout(timer);
    unresolvedReleaseTimers.delete(queueKey);
  }
}

export function hasUnresolvedReleases(queueKey: string): boolean {
  const bucket = unresolvedReleasesByQueue.get(queueKey);
  return bucket !== undefined && bucket.size > 0;
}

export function resetUnresolvedReleaseAttempts(queueKey: string): void {
  unresolvedReleaseAttempts.delete(queueKey);
}

export function clearAllUnresolvedReleases(queueKey: string): void {
  unresolvedReleasesByQueue.delete(queueKey);
  cancelUnresolvedReleaseTimer(queueKey);
  unresolvedReleaseAttempts.delete(queueKey);
  unresolvedReleaseFnByQueue.delete(queueKey);
  notifyUnresolvedReleaseListeners(queueKey);
}

export function clearUnresolvedRelease(queueKey: string, tabId: string | null): void {
  const bucket = unresolvedReleasesByQueue.get(queueKey);
  if (!bucket) return;
  bucket.delete(tabId ?? "");
  if (bucket.size === 0) {
    clearAllUnresolvedReleases(queueKey);
  } else {
    notifyUnresolvedReleaseListeners(queueKey);
  }
}

export function enqueueTargetControlOp<T>(queueKey: string, op: () => Promise<T>): Promise<T> {
  const previous = targetControlQueues.get(queueKey);
  let releaseTail!: () => void;
  const tail = new Promise<void>((resolve) => {
    releaseTail = resolve;
  });
  const chained = previous ? previous.then(() => tail) : tail;
  targetControlQueues.set(queueKey, chained);

  const run = (): Promise<T> => {
    try {
      return Promise.resolve(op());
    } catch (error) {
      return Promise.reject(error);
    }
  };

  const execution = previous ? previous.catch(() => undefined).then(run) : run();
  return execution.finally(() => {
    releaseTail();
    if (targetControlQueues.get(queueKey) === chained) {
      targetControlQueues.delete(queueKey);
    }
  });
}

export function scheduleUnresolvedReleaseReconcile<TState>(
  queueKey: string,
  releaseFn: ReleaseCommandFn<TState>,
): void {
  unresolvedReleaseFnByQueue.set(queueKey, releaseFn as ReleaseCommandFn<unknown>);
  if (!hasUnresolvedReleases(queueKey)) {
    cancelUnresolvedReleaseTimer(queueKey);
    unresolvedReleaseAttempts.delete(queueKey);
    return;
  }
  if (unresolvedReleaseTimers.has(queueKey)) {
    return;
  }
  const attempt = unresolvedReleaseAttempts.get(queueKey) ?? 0;
  const delayMs = Math.min(
    UNRESOLVED_RELEASE_BASE_DELAY_MS * 2 ** Math.min(attempt, UNRESOLVED_RELEASE_MAX_BACKOFF_EXP),
    UNRESOLVED_RELEASE_MAX_DELAY_MS,
  );
  const timer = setTimeout(() => {
    unresolvedReleaseTimers.delete(queueKey);
    if (!hasUnresolvedReleases(queueKey)) {
      unresolvedReleaseAttempts.delete(queueKey);
      return;
    }
    unresolvedReleaseAttempts.set(queueKey, Math.min(attempt + 1, UNRESOLVED_RELEASE_MAX_BACKOFF_EXP));
    void enqueueTargetControlOp(queueKey, async () => {
      const fn = unresolvedReleaseFnByQueue.get(queueKey);
      if (!fn || !hasUnresolvedReleases(queueKey)) return;
      const outcome = await reconcileUnresolvedReleases(queueKey, fn);
      if (!outcome.ok && hasUnresolvedReleases(queueKey)) {
        scheduleUnresolvedReleaseReconcile(queueKey, fn);
      }
    });
  }, delayMs);
  unresolvedReleaseTimers.set(queueKey, timer);
}

export function recordUnresolvedRelease<TState>(
  queueKey: string,
  target: PendingReleaseTarget,
  errorMessage: string,
  releaseFn: ReleaseCommandFn<TState>,
): void {
  let bucket = unresolvedReleasesByQueue.get(queueKey);
  if (!bucket) {
    bucket = new Map();
    unresolvedReleasesByQueue.set(queueKey, bucket);
  }
  bucket.set(target.tabId ?? "", { target, errorMessage });
  unresolvedReleaseAttempts.delete(queueKey);
  notifyUnresolvedReleaseListeners(queueKey);
  scheduleUnresolvedReleaseReconcile(queueKey, releaseFn);
}

export async function reconcileUnresolvedReleases<TState>(
  queueKey: string,
  releaseFn: ReleaseCommandFn<TState>,
): Promise<LiveViewQueueActionResult> {
  const bucket = unresolvedReleasesByQueue.get(queueKey);
  if (!bucket || bucket.size === 0) {
    return { ok: true };
  }
  let firstError: string | undefined;
  for (const [tabKey, entry] of bucket) {
    const { target } = entry;
    let res: AsyncResult.AsyncResult<TState | null, unknown> | undefined;
    try {
      res = await releaseFn({
        environmentId: target.environmentId,
        input: {
          threadId: target.threadId,
          surface: target.surface,
          ...(target.tabId !== null ? { tabId: target.tabId } : {}),
        },
      });
    } catch (error) {
      if (isLiveViewSessionClosedError(error)) {
        clearAllUnresolvedReleases(queueKey);
        return { ok: true };
      }
      const errMsg =
        error instanceof Error && error.message.trim().length > 0
          ? error.message.trim()
          : "Could not release control.";
      bucket.set(tabKey, { target, errorMessage: errMsg });
      firstError ??= errMsg;
      continue;
    }
    if (res !== undefined && AsyncResult.isFailure(res)) {
      if (isLiveViewSessionClosedCause(res.cause)) {
        clearAllUnresolvedReleases(queueKey);
        return { ok: true };
      }
      const errMsg = formatLiveViewActionError(res.cause, "Could not release control.");
      bucket.set(tabKey, { target, errorMessage: errMsg });
      firstError ??= errMsg;
    } else {
      bucket.delete(tabKey);
    }
  }
  if (bucket.size === 0) {
    clearAllUnresolvedReleases(queueKey);
    return { ok: true };
  }
  notifyUnresolvedReleaseListeners(queueKey);
  return { ok: false, errorMessage: firstError ?? "Could not release control." };
}
