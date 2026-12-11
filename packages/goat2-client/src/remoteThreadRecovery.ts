// How an open remote thread recovers when its subscription fails because its machine could not be reached: the view
// keeps its lines and subscribes again from its cursor after a backoff, so a dropped stream never leaves the thread blank
// until someone switches away and back (owner bug 2026-12-11). The host already re-dials a dropped stream a few times
// (goat2-host-ws remote_thread.rs REDIAL_BACKOFF); this covers a machine that stayed away longer than that.
import { backoffCeilingMs, type BackoffPolicy } from "./backoff.ts";
import type { TimerPort } from "./ports.ts";

/** Subscription errors a viewed remote thread retries on its own: its machine was offline or unreachable. */
export const RECOVERABLE_THREAD_VIEW_ERRORS: ReadonlySet<string> = new Set(["remote_unreachable"]);

/** 1 s, 2 s, 4 s ... up to 30 s between attempts while the view stays open. */
export const REMOTE_THREAD_RETRY_POLICY: BackoffPolicy = { baseMs: 1_000, maxMs: 30_000 };

export function isRecoverableThreadViewError(code: string | null | undefined): boolean {
  return code !== null && code !== undefined && RECOVERABLE_THREAD_VIEW_ERRORS.has(code);
}

interface Pending<H> {
  attempt: number;
  timer: H | null;
  readonly nodeId: string;
}

/**
 * The retry schedule of failed remote thread views, by view key. failed() arms the next attempt; resume (the client's)
 * runs when it is due or when the machine is heard from again (machineBack); succeeded()/forget() end the schedule.
 */
export class RemoteThreadRecovery<H> {
  private readonly pending = new Map<string, Pending<H>>();
  private readonly timers: TimerPort<H>;
  private readonly resume: (threadId: string) => void;
  private readonly policy: BackoffPolicy;

  constructor(timers: TimerPort<H>, resume: (threadId: string) => void, policy: BackoffPolicy = REMOTE_THREAD_RETRY_POLICY) {
    this.timers = timers;
    this.resume = resume;
    this.policy = policy;
  }

  /** The view's subscription failed with code; true when a retry is armed. Any other code ends the schedule. */
  failed(threadId: string, nodeId: string, code: string): boolean {
    if (!isRecoverableThreadViewError(code)) {
      this.forget(threadId);
      return false;
    }
    const entry = this.pending.get(threadId) ?? { attempt: 0, timer: null, nodeId };
    if (entry.timer !== null) this.timers.clearTimeout(entry.timer);
    const delay = backoffCeilingMs(entry.attempt, this.policy);
    entry.attempt += 1;
    entry.timer = this.timers.setTimeout(() => {
      entry.timer = null;
      this.resume(threadId);
    }, delay);
    this.pending.set(threadId, entry);
    return true;
  }

  /** The machine's cards started over (it is linked again): its views waiting for a retry try now. */
  machineBack(nodeId: string): void {
    for (const [threadId, entry] of [...this.pending]) {
      if (entry.nodeId !== nodeId || entry.timer === null) continue;
      this.timers.clearTimeout(entry.timer);
      entry.timer = null;
      this.resume(threadId);
    }
  }

  /** The view caught up, closed or retried by hand: no attempt pending, the next failure starts the ladder over. */
  forget(threadId: string): void {
    const entry = this.pending.get(threadId);
    if (!entry) return;
    if (entry.timer !== null) this.timers.clearTimeout(entry.timer);
    this.pending.delete(threadId);
  }

  /** The connection closed: reopening resubscribes every watched view. */
  clear(): void {
    for (const threadId of [...this.pending.keys()]) this.forget(threadId);
  }

  /** True while an attempt is scheduled or in flight for the view. */
  has(threadId: string): boolean {
    return this.pending.has(threadId);
  }
}
