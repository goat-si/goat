// Pure requestAnimationFrame wheel & non-drag pointer-move coalescer plus drag-stuck recovery
// helpers for interactive RemoteBrowserLiveView. Kept zero-React for deterministic unit testing.
import type { LiveViewInputEvent, LiveViewMouseButton } from "@goat2/contracts-rs";
import {
  clampLiveWheelDelta,
  MAX_LIVE_WHEEL_DELTA,
  type LiveViewportPoint,
} from "./remoteBrowserInput";

export type LiveWheelInputEvent = Extract<LiveViewInputEvent, { type: "wheel" }>;
export type LiveMouseInputEvent = Extract<LiveViewInputEvent, { type: "mouse" }>;

export interface ActiveLiveDrag {
  readonly pointerId: number | null;
  readonly button: LiveViewMouseButton;
  release?: (point?: LiveViewportPoint | null, modifiers?: number) => void;
  x: number;
  y: number;
  modifiers: number;
}

export interface LiveViewInputCoalescer {
  enqueueWheel(event: LiveWheelInputEvent, dispatch?: (event: LiveViewInputEvent) => void): void;
  enqueueMove(event: LiveMouseInputEvent, dispatch?: (event: LiveViewInputEvent) => void): void;
  flush(dispatch?: (event: LiveViewInputEvent) => void): void;
  clear(): void;
  hasPending(): boolean;
}

export interface LiveViewInputCoalescerOptions {
  readonly dispatch?: (event: LiveViewInputEvent) => void;
  readonly requestFrame?: (cb: FrameRequestCallback) => number;
  readonly cancelFrame?: (id: number) => void;
}

function sameWheelAxisSign(a: number, b: number): boolean {
  return a === 0 || b === 0 || (a > 0) === (b > 0);
}

function canCoalesceWheel(pending: LiveWheelInputEvent, next: LiveWheelInputEvent): boolean {
  if (pending.x !== next.x || pending.y !== next.y || pending.modifiers !== next.modifiers) {
    return false;
  }
  if (!sameWheelAxisSign(pending.deltaX, next.deltaX) || !sameWheelAxisSign(pending.deltaY, next.deltaY)) {
    return false;
  }
  const sumX = pending.deltaX + next.deltaX;
  const sumY = pending.deltaY + next.deltaY;
  return Math.abs(sumX) <= MAX_LIVE_WHEEL_DELTA && Math.abs(sumY) <= MAX_LIVE_WHEEL_DELTA;
}

/**
 * Coalesces high-frequency wheel deltas (same coordinate, same sign, same modifiers) and non-drag
 * pointer moves into at most one RPC per animation frame while preserving causal ordering and
 * flushing cleanly before clicks, keys, IME commits, control release, or unmount.
 */
export function createLiveViewInputCoalescer(
  options: LiveViewInputCoalescerOptions = {},
): LiveViewInputCoalescer {
  let pendingWheel: LiveWheelInputEvent | null = null;
  let pendingMove: LiveMouseInputEvent | null = null;
  let rafId: number | null = null;
  let activeDispatch: ((event: LiveViewInputEvent) => void) | null = options.dispatch ?? null;

  const scheduleFrame = (cb: FrameRequestCallback): number | null => {
    if (options.requestFrame) return options.requestFrame(cb);
    if (typeof globalThis.requestAnimationFrame === "function") {
      return globalThis.requestAnimationFrame(cb);
    }
    return null;
  };

  const cancelScheduledFrame = () => {
    if (rafId === null) return;
    const id = rafId;
    rafId = null;
    if (options.cancelFrame) {
      options.cancelFrame(id);
    } else if (typeof globalThis.cancelAnimationFrame === "function") {
      globalThis.cancelAnimationFrame(id);
    }
  };

  const emit = (event: LiveViewInputEvent, dispatchOverride?: (event: LiveViewInputEvent) => void) => {
    const target = dispatchOverride ?? activeDispatch;
    target?.(event);
  };

  const flushWheelOnly = (dispatchOverride?: (event: LiveViewInputEvent) => void) => {
    if (pendingWheel === null) return;
    const wheel = pendingWheel;
    pendingWheel = null;
    emit(wheel, dispatchOverride);
  };

  const flushMoveOnly = (dispatchOverride?: (event: LiveViewInputEvent) => void) => {
    if (pendingMove === null) return;
    const move = pendingMove;
    pendingMove = null;
    emit(move, dispatchOverride);
  };

  const flush = (dispatchOverride?: (event: LiveViewInputEvent) => void) => {
    if (dispatchOverride) activeDispatch = dispatchOverride;
    cancelScheduledFrame();
    flushMoveOnly(dispatchOverride);
    flushWheelOnly(dispatchOverride);
  };

  const ensureScheduled = () => {
    if (rafId !== null) return;
    const id = scheduleFrame(() => {
      rafId = null;
      flushMoveOnly();
      flushWheelOnly();
    });
    if (id === null) {
      // Non-browser environment without requestAnimationFrame: dispatch immediately.
      flushMoveOnly();
      flushWheelOnly();
      return;
    }
    rafId = id;
  };

  return {
    enqueueWheel(event, dispatchOverride) {
      if (dispatchOverride) activeDispatch = dispatchOverride;
      const normalized: LiveWheelInputEvent = {
        type: "wheel",
        x: event.x,
        y: event.y,
        deltaX: clampLiveWheelDelta(event.deltaX),
        deltaY: clampLiveWheelDelta(event.deltaY),
        modifiers: event.modifiers,
      };
      if (normalized.deltaX === 0 && normalized.deltaY === 0) return;
      if (pendingMove !== null) {
        flushMoveOnly(dispatchOverride);
      }
      if (pendingWheel !== null) {
        if (canCoalesceWheel(pendingWheel, normalized)) {
          pendingWheel = {
            ...pendingWheel,
            deltaX: clampLiveWheelDelta(pendingWheel.deltaX + normalized.deltaX),
            deltaY: clampLiveWheelDelta(pendingWheel.deltaY + normalized.deltaY),
          };
          ensureScheduled();
          return;
        }
        flushWheelOnly(dispatchOverride);
      }
      pendingWheel = normalized;
      ensureScheduled();
    },

    enqueueMove(event, dispatchOverride) {
      if (dispatchOverride) activeDispatch = dispatchOverride;
      if (pendingWheel !== null) {
        flushWheelOnly(dispatchOverride);
      }
      pendingMove = event;
      ensureScheduled();
    },

    flush,

    clear() {
      cancelScheduledFrame();
      pendingMove = null;
      pendingWheel = null;
    },

    hasPending() {
      return pendingMove !== null || pendingWheel !== null;
    },
  };
}

/** Builds a safe synthetic `mouse up` cleanup event to clear a stuck pointer drag on the remote tab. */
export function buildDragRecoveryMouseUp(
  drag: ActiveLiveDrag,
  point?: LiveViewportPoint | null,
  modifiers = 0,
): LiveMouseInputEvent {
  return {
    type: "mouse",
    action: "up",
    x: point ? point.x : drag.x,
    y: point ? point.y : drag.y,
    button: drag.button === "none" ? "left" : drag.button,
    buttons: 0,
    clickCount: 1,
    modifiers,
  };
}
