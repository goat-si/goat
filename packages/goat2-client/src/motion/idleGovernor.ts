import { MOTION_TOKENS } from "./tokens.ts";

export type IdleMotionState = "active" | "resting" | "paused";

export interface MotionTimerScheduler {
  readonly now: () => number;
  readonly setTimeout: (callback: () => void, delayMs: number) => unknown;
  readonly clearTimeout: (handle: unknown) => void;
}

export interface IdleMotionSnapshot {
  readonly state: IdleMotionState;
  readonly resting: boolean;
  readonly paused: boolean;
  readonly pageVisible: boolean;
  readonly reducedMotion: boolean;
}

export interface IdleMotionGovernorOptions {
  readonly scheduler: MotionTimerScheduler;
  readonly idleFreezeMs?: number;
  readonly pageVisible?: boolean;
  readonly reducedMotion?: boolean;
}

export interface IdleMotionGovernor {
  readonly markActivity: () => void;
  readonly setPageVisible: (visible: boolean) => void;
  readonly setReducedMotion: (reduced: boolean) => void;
  readonly getSnapshot: () => IdleMotionSnapshot;
  readonly subscribe: (listener: () => void) => () => void;
  readonly dispose: () => void;
}

function buildSnapshot(
  state: IdleMotionState,
  pageVisible: boolean,
  reducedMotion: boolean,
): IdleMotionSnapshot {
  return {
    state,
    resting: state === "resting",
    paused: state !== "active",
    pageVisible,
    reducedMotion,
  };
}

/**
 * Deterministic state machine that freezes ambient infinite animations after an idle threshold
 * (default 20s), immediately pauses when the surface is hidden or reduced motion is enabled,
 * and wakes cleanly when user activity resumes.
 */
export function createIdleMotionGovernor(options: IdleMotionGovernorOptions): IdleMotionGovernor {
  const { scheduler } = options;
  const idleFreezeMs = Math.max(0, options.idleFreezeMs ?? MOTION_TOKENS.governance.idleFreezeMs);
  const listeners = new Set<() => void>();

  let pageVisible = options.pageVisible ?? true;
  let reducedMotion = options.reducedMotion ?? false;
  let state: IdleMotionState = !pageVisible || reducedMotion ? "paused" : "active";
  let snapshot = buildSnapshot(state, pageVisible, reducedMotion);
  let timerHandle: unknown = null;
  let hasTimer = false;
  let disposed = false;

  const clearTimer = () => {
    if (!hasTimer) return;
    scheduler.clearTimeout(timerHandle);
    timerHandle = null;
    hasTimer = false;
  };

  const emitIfChanged = () => {
    const next = buildSnapshot(state, pageVisible, reducedMotion);
    if (
      next.state === snapshot.state &&
      next.pageVisible === snapshot.pageVisible &&
      next.reducedMotion === snapshot.reducedMotion
    ) {
      return;
    }
    snapshot = next;
    for (const listener of listeners) listener();
  };

  const armIdleTimer = () => {
    clearTimer();
    if (disposed || state !== "active") return;
    hasTimer = true;
    timerHandle = scheduler.setTimeout(() => {
      hasTimer = false;
      timerHandle = null;
      if (disposed || state !== "active") return;
      state = "resting";
      emitIfChanged();
    }, idleFreezeMs);
  };

  const reconcileGate = () => {
    if (disposed) return;
    if (!pageVisible || reducedMotion) {
      clearTimer();
      state = "paused";
      emitIfChanged();
      return;
    }
    if (state === "paused") {
      state = "active";
      armIdleTimer();
      emitIfChanged();
    }
  };

  if (state === "active") armIdleTimer();

  return {
    markActivity: () => {
      if (disposed) return;
      if (!pageVisible || reducedMotion) return;
      state = "active";
      armIdleTimer();
      emitIfChanged();
    },
    setPageVisible: (visible) => {
      if (disposed || visible === pageVisible) return;
      pageVisible = visible;
      reconcileGate();
      emitIfChanged();
    },
    setReducedMotion: (reduced) => {
      if (disposed || reduced === reducedMotion) return;
      reducedMotion = reduced;
      reconcileGate();
      emitIfChanged();
    },
    getSnapshot: () => snapshot,
    subscribe: (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    dispose: () => {
      if (disposed) return;
      disposed = true;
      clearTimer();
      listeners.clear();
    },
  };
}
