import {
  createIdleMotionGovernor,
  type IdleMotionSnapshot,
  type MotionTimerScheduler,
} from "./idleGovernor.ts";
import { MOTION_TOKENS } from "./tokens.ts";

/** Timers plus one display frame source (requestAnimationFrame on the web). */
export interface MotionFrameScheduler extends MotionTimerScheduler {
  readonly requestFrame: (callback: (timeMs: number) => void) => unknown;
  readonly cancelFrame: (handle: unknown) => void;
}

export interface MotionClock {
  /** Every phase is measured from 0 on the scheduler's clock (performance.now and the document timeline on the web). */
  readonly startTime: 0;
  readonly now: () => number;
  /** One-shot work in the next shared display frame; the same function scheduled twice runs once. */
  readonly schedule: (task: (timeMs: number) => void) => void;
  /** Something moved (an animation started, streamed text appeared): stay awake for another idle window. */
  readonly markDelta: () => void;
  /** The person did something. */
  readonly markActivity: () => void;
  readonly setPageVisible: (visible: boolean) => void;
  readonly setReducedMotion: (reduced: boolean) => void;
  readonly getSnapshot: () => IdleMotionSnapshot;
  readonly subscribeState: (listener: () => void) => () => void;
  readonly dispose: () => void;
}

export interface MotionClockOptions {
  readonly scheduler: MotionFrameScheduler;
  readonly idleFreezeMs?: number;
  readonly pageVisible?: boolean;
  readonly reducedMotion?: boolean;
}

/**
 * The shared motion clock of a surface. Frame work runs in one display frame request however many callers scheduled
 * it; the clock rests after idleFreezeMs (20s) without a motion delta or user activity, and while it rests, is hidden
 * or runs under reduced motion it requests no frames at all, so an idle surface wakes the display loop zero times.
 * Work scheduled meanwhile waits and runs in the first frame after a delta, activity or the surface showing again.
 * A delta never wakes a hidden page or reduced motion.
 */
export function createMotionClock(options: MotionClockOptions): MotionClock {
  const { scheduler } = options;
  const governor = createIdleMotionGovernor({
    scheduler,
    idleFreezeMs: options.idleFreezeMs ?? MOTION_TOKENS.governance.idleFreezeMs,
    pageVisible: options.pageVisible ?? true,
    reducedMotion: options.reducedMotion ?? false,
  });
  const tasks = new Set<(timeMs: number) => void>();
  let frameHandle: unknown = null;
  let framePending = false;
  let disposed = false;

  const cancelFrame = () => {
    if (!framePending) return;
    scheduler.cancelFrame(frameHandle);
    frameHandle = null;
    framePending = false;
  };

  const runFrame = (timeMs: number) => {
    framePending = false;
    frameHandle = null;
    if (disposed) return;
    const due = [...tasks];
    tasks.clear();
    for (const task of due) task(timeMs);
    requestFrameIfNeeded();
  };

  function requestFrameIfNeeded() {
    if (disposed || framePending || tasks.size === 0) return;
    if (governor.getSnapshot().paused) return;
    framePending = true;
    frameHandle = scheduler.requestFrame(runFrame);
  }

  const unsubscribeGovernor = governor.subscribe(() => {
    if (governor.getSnapshot().paused) cancelFrame();
    else requestFrameIfNeeded();
  });

  return {
    startTime: 0,
    now: () => scheduler.now(),
    schedule: (task) => {
      if (disposed) return;
      tasks.add(task);
      requestFrameIfNeeded();
    },
    markDelta: () => {
      if (!disposed) governor.markActivity();
    },
    markActivity: () => {
      if (!disposed) governor.markActivity();
    },
    setPageVisible: (visible) => governor.setPageVisible(visible),
    setReducedMotion: (reduced) => governor.setReducedMotion(reduced),
    getSnapshot: () => governor.getSnapshot(),
    subscribeState: (listener) => governor.subscribe(listener),
    dispose: () => {
      if (disposed) return;
      disposed = true;
      cancelFrame();
      tasks.clear();
      unsubscribeGovernor();
      governor.dispose();
    },
  };
}
