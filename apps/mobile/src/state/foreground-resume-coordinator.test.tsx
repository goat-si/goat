// @vitest-environment jsdom
import { act } from "react";
import { createRoot } from "react-dom/client";
import { afterEach, describe, expect, it, vi } from "vite-plus/test";

const rnMocks = vi.hoisted(() => {
  const listeners = new Map<string, Set<(state?: string) => void>>();
  let addCount = 0;
  let currentState = "active";
  const AppState = {
    get currentState() {
      return currentState;
    },
    setCurrentState(next: string) {
      currentState = next;
    },
    addEventListener(type: string, listener: (state?: string) => void) {
      addCount += 1;
      const set = listeners.get(type) ?? new Set();
      set.add(listener);
      listeners.set(type, set);
      return {
        remove() {
          set.delete(listener);
        },
      };
    },
    emit(type: string, state?: string) {
      if (type === "change" && state !== undefined) {
        currentState = state;
      }
      for (const listener of [...(listeners.get(type) ?? [])]) {
        listener(state);
      }
    },
    reset() {
      listeners.clear();
      addCount = 0;
      currentState = "active";
    },
    get addCount() {
      return addCount;
    },
    listenerCount(type: string) {
      return listeners.get(type)?.size ?? 0;
    },
  };
  return { AppState, platformOS: "ios" as string };
});

vi.mock("react-native", () => ({
  AppState: rnMocks.AppState,
  Platform: {
    get OS() {
      return rnMocks.platformOS;
    },
  },
}));

vi.mock("expo", () => ({
  requireNativeModule: () => ({
    is24HourFormat: () => true,
  }),
}));

import {
  createForegroundResumeCoordinator,
  foregroundResumeCoordinator,
  installForegroundResumeCoordinator,
  resetForegroundResumeCoordinatorForTests,
} from "./foreground-resume-coordinator";
import { useResumeSafeAnimationActive } from "./use-resume-safe-animation";

function manualScheduler() {
  const frames: Array<() => void> = [];
  const idles: Array<() => void> = [];
  return {
    scheduler: {
      requestFrame(cb: () => void) {
        frames.push(cb);
        return () => {
          const idx = frames.indexOf(cb);
          if (idx >= 0) frames.splice(idx, 1);
        };
      },
      requestIdle(cb: () => void) {
        idles.push(cb);
        return () => {
          const idx = idles.indexOf(cb);
          if (idx >= 0) idles.splice(idx, 1);
        };
      },
    },
    flushFrame() {
      const due = frames.splice(0, frames.length);
      for (const cb of due) cb();
    },
    flushIdle() {
      const due = idles.splice(0, idles.length);
      for (const cb of due) cb();
    },
    pendingFrames: () => frames.length,
    pendingIdles: () => idles.length,
  };
}

afterEach(() => {
  rnMocks.AppState.reset();
  rnMocks.platformOS = "ios";
  resetForegroundResumeCoordinatorForTests();
  vi.useRealTimers();
});

describe("createForegroundResumeCoordinator", () => {
  it("registers a single native AppState subscription across many consumers and orders urgent -> afterPaint -> deferred", () => {
    const clock = manualScheduler();
    const coordinator = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "ios",
      scheduler: clock.scheduler,
    });
    const events: string[] = [];
    const disposers = [
      coordinator.install(),
      coordinator.subscribeBackground(() => events.push("background")),
      coordinator.subscribeLeave((reason) => events.push(`leave:${reason}`)),
      coordinator.subscribeResume("urgent", () => events.push("urgent")),
      coordinator.subscribeResume("afterPaint", () => events.push("afterPaint")),
      coordinator.subscribeResume("deferred", () => events.push("deferred")),
    ];

    expect(rnMocks.AppState.addCount).toBe(1);
    expect(coordinator.nativeSubscriptionCount()).toBe(1);

    // iOS active -> inactive -> background fires leave ONCE (deduplicated) and background once.
    rnMocks.AppState.emit("change", "inactive");
    rnMocks.AppState.emit("change", "background");
    expect(events).toEqual(["leave:inactive", "background"]);
    expect(coordinator.isBackgrounded()).toBe(true);
    expect(coordinator.isBackgroundRenderPaused()).toBe(true);
    expect(coordinator.isForegroundResumeSettling()).toBe(true);

    // Return to active: only urgent fires on Frame 0; afterPaint and deferred wait.
    rnMocks.AppState.emit("change", "active");
    expect(events).toEqual(["leave:inactive", "background", "urgent"]);
    expect(coordinator.isBackgrounded()).toBe(false);
    expect(coordinator.isBackgroundRenderPaused()).toBe(true);
    expect(coordinator.isForegroundResumeSettling()).toBe(true);
    expect(clock.pendingFrames()).toBe(1);
    expect(clock.pendingIdles()).toBe(0);

    clock.flushFrame();
    expect(events).toEqual(["leave:inactive", "background", "urgent", "afterPaint"]);
    expect(coordinator.isBackgroundRenderPaused()).toBe(false);
    expect(coordinator.isForegroundResumeSettling()).toBe(true);
    expect(clock.pendingIdles()).toBe(1);

    clock.flushIdle();
    expect(events).toEqual(["leave:inactive", "background", "urgent", "afterPaint", "deferred"]);
    expect(coordinator.isForegroundResumeSettling()).toBe(false);

    for (const dispose of disposers) dispose();
    expect(rnMocks.AppState.listenerCount("change")).toBe(0);
  });

  it("cancels pending deferred resume work immediately when re-backgrounded", () => {
    const clock = manualScheduler();
    const coordinator = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "ios",
      scheduler: clock.scheduler,
    });
    const events: string[] = [];
    coordinator.subscribeResume("afterPaint", () => events.push("afterPaint"));
    coordinator.subscribeResume("deferred", () => events.push("deferred"));

    rnMocks.AppState.emit("change", "background");
    rnMocks.AppState.emit("change", "active");
    expect(clock.pendingFrames()).toBe(1);

    // App goes back to background before Frame 1 fires.
    rnMocks.AppState.emit("change", "background");
    expect(clock.pendingFrames()).toBe(0);
    clock.flushFrame();
    clock.flushIdle();
    expect(events).toEqual([]);

    // Next real resume completes cleanly.
    rnMocks.AppState.emit("change", "active");
    clock.flushFrame();
    clock.flushIdle();
    expect(events).toEqual(["afterPaint", "deferred"]);
    coordinator.dispose();
  });

  it("does not drop a pending resume or trigger a storm on transient inactive -> active (Control Center / Face ID)", () => {
    const clock = manualScheduler();
    const coordinator = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "ios",
      scheduler: clock.scheduler,
    });
    const events: string[] = [];
    coordinator.subscribeLeave((reason) => events.push(`leave:${reason}`));
    coordinator.subscribeResume("urgent", () => events.push("urgent"));
    coordinator.subscribeResume("afterPaint", () => events.push("afterPaint"));
    coordinator.subscribeResume("deferred", () => events.push("deferred"));

    // Transient inactive -> active while already active never runs a full warm-resume storm.
    rnMocks.AppState.emit("change", "inactive");
    rnMocks.AppState.emit("change", "active");
    expect(events).toEqual(["leave:inactive"]);
    expect(clock.pendingFrames()).toBe(0);
    expect(coordinator.isForegroundResumeSettling()).toBe(false);

    // Transient inactive mid-resume pauses timers and resumes them on active without losing deferred work.
    events.length = 0;
    rnMocks.AppState.emit("change", "background");
    rnMocks.AppState.emit("change", "active");
    clock.flushFrame();
    expect(events).toEqual(["leave:background", "urgent", "afterPaint"]);
    expect(clock.pendingIdles()).toBe(1);

    rnMocks.AppState.emit("change", "inactive");
    expect(clock.pendingIdles()).toBe(0);

    rnMocks.AppState.emit("change", "active");
    expect(clock.pendingIdles()).toBe(1);
    clock.flushIdle();
    expect(events).toEqual(["leave:background", "urgent", "afterPaint", "leave:inactive", "deferred"]);
    expect(coordinator.isForegroundResumeSettling()).toBe(false);
    coordinator.dispose();
  });

  it("supports optional background retry callback after an earlier inactive leave", () => {
    const clock = manualScheduler();
    const coordinator = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "ios",
      scheduler: clock.scheduler,
    });
    const reasons: string[] = [];
    coordinator.subscribeLeave((reason) => reasons.push(reason), {
      includeBackgroundAfterLeave: true,
    });

    rnMocks.AppState.emit("change", "inactive");
    rnMocks.AppState.emit("change", "background");
    expect(reasons).toEqual(["inactive", "background"]);
    coordinator.dispose();
  });

  it("never wedges afterPaint/deferred on Android blur mid-resume and resets firstLeave on focus", () => {
    const clock = manualScheduler();
    rnMocks.platformOS = "android";
    const coordinator = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "android",
      scheduler: clock.scheduler,
    });
    const leaves: Array<{ reason: string; firstLeave: boolean }> = [];
    const phases: string[] = [];
    coordinator.subscribeLeave(
      (reason, firstLeave) => leaves.push({ reason, firstLeave }),
      { includeBackgroundAfterLeave: true },
    );
    coordinator.subscribeResume("urgent", () => phases.push("urgent"));
    coordinator.subscribeResume("afterPaint", () => phases.push("afterPaint"));
    coordinator.subscribeResume("deferred", () => phases.push("deferred"));

    // Split-screen/DeX: background -> active -> Android blur before afterPaint -> never wedges!
    rnMocks.AppState.emit("change", "background");
    rnMocks.AppState.emit("change", "active");
    expect(coordinator.isBackgroundRenderPaused()).toBe(true);
    expect(coordinator.isForegroundResumeSettling()).toBe(true);

    rnMocks.AppState.emit("blur");
    clock.flushFrame();
    expect(coordinator.isBackgroundRenderPaused()).toBe(false);
    clock.flushIdle();
    expect(coordinator.isForegroundResumeSettling()).toBe(false);
    expect(phases).toEqual(["urgent", "afterPaint", "deferred"]);

    // Transient blur -> focus resets firstLeave without triggering a warm resume storm.
    rnMocks.AppState.emit("focus");
    rnMocks.AppState.emit("change", "background");
    expect(leaves).toEqual([
      { reason: "background", firstLeave: true },
      { reason: "blur", firstLeave: true },
      { reason: "background", firstLeave: true },
    ]);
    expect(phases).toEqual(["urgent", "afterPaint", "deferred"]);
    coordinator.dispose();
  });

  it("notifies existing flag subscribers on late attach() and preserves first leave from unknown state", () => {
    const clock = manualScheduler();
    const coordinator = createForegroundResumeCoordinator({ scheduler: clock.scheduler });
    const pauseEvents: boolean[] = [];
    const settleEvents: boolean[] = [];
    coordinator.subscribeBackgroundRenderPaused(() =>
      pauseEvents.push(coordinator.isBackgroundRenderPaused()),
    );
    coordinator.subscribeResumeSettling(() =>
      settleEvents.push(coordinator.isForegroundResumeSettling()),
    );

    rnMocks.AppState.setCurrentState("background");
    coordinator.attach(rnMocks.AppState, "ios");
    expect(pauseEvents).toEqual([true]);
    expect(settleEvents).toEqual([true]);

    // Unknown initial state does not suppress first leave on unknown -> background.
    coordinator.dispose();
    rnMocks.AppState.reset();
    rnMocks.AppState.setCurrentState("unknown");
    const leaves: Array<{ reason: string; firstLeave: boolean }> = [];
    const coordinator2 = createForegroundResumeCoordinator({
      appState: rnMocks.AppState,
      platformOS: "ios",
      scheduler: clock.scheduler,
    });
    coordinator2.subscribeLeave((reason, firstLeave) => leaves.push({ reason, firstLeave }));
    rnMocks.AppState.emit("change", "background");
    expect(leaves).toEqual([{ reason: "background", firstLeave: true }]);
    coordinator2.dispose();
  });
});

describe("useResumeSafeAnimationActive", () => {
  it("stays active on cold launch, pauses on background, holds paused on Frame 0 of active, then re-enables after settle", () => {
    vi.useFakeTimers();
    (globalThis as { IS_REACT_ACT_ENVIRONMENT?: boolean }).IS_REACT_ACT_ENVIRONMENT = true;
    const states: boolean[] = [];

    function Probe() {
      const animate = useResumeSafeAnimationActive();
      states.push(animate);
      return null;
    }

    const stopCoordinator = installForegroundResumeCoordinator(rnMocks.AppState, "ios");
    const root = createRoot(document.createElement("div"));
    act(() => root.render(<Probe />));
    expect(states.at(-1)).toBe(true);

    act(() => {
      rnMocks.AppState.emit("change", "background");
    });
    expect(states.at(-1)).toBe(false);

    // Frame 0 of warm resume: animations stay paused while catch-up commits!
    act(() => {
      rnMocks.AppState.emit("change", "active");
    });
    expect(states.at(-1)).toBe(false);
    expect(foregroundResumeCoordinator.isForegroundResumeSettling()).toBe(true);

    // After afterPaint + idle settle completes, animations smoothly re-enable.
    act(() => {
      vi.advanceTimersByTime(1000);
    });
    expect(foregroundResumeCoordinator.isForegroundResumeSettling()).toBe(false);
    expect(states.at(-1)).toBe(true);

    act(() => root.unmount());
    stopCoordinator();
  });
});
