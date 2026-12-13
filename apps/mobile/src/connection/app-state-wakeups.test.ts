import { describe, expect, it } from "@effect/vitest";
import { QUIET_RESUME_MS as RUNTIME_QUIET_RESUME_MS } from "@goat2/client-runtime/connection";

import {
  FOREGROUND_CLOCK_JUMP_THRESHOLD_MS,
  FOREGROUND_WAKE_WATCH_INTERVAL_MS,
  MOBILE_LONG_BACKGROUND_AFTER_MS,
  QUIET_RESUME_MS,
  RESUME_DEFERRED_WORK_MS,
  createResumeDeferredRunner,
  createNetworkPathChangeTracker,
  detectForegroundClockJump,
  mapNetworkStateToAccountRoomState,
  mobileApplicationActiveWakeup,
  selectActiveSocketsToProbe,
} from "./app-state-wakeups";

describe("mobileApplicationActiveWakeup", () => {
  it("defers resume housekeeping, folds rapid active/inactive bounces into one run and cancels on background", () => {
    const timers = new Map<number, { readonly at: number; readonly callback: () => void }>();
    let clock = 0;
    let nextId = 1;
    const advance = (ms: number) => {
      clock += ms;
      for (const [id, timer] of [...timers].sort((a, b) => a[1].at - b[1].at)) {
        if (timer.at > clock || !timers.has(id)) continue;
        timers.delete(id);
        timer.callback();
      }
    };
    let runs = 0;
    const runner = createResumeDeferredRunner(() => (runs += 1), {
      setTimer: (callback, delayMs) => {
        const id = nextId++;
        timers.set(id, { at: clock + delayMs, callback });
        return id;
      },
      clearTimer: (handle) => timers.delete(handle as number),
    });
    runner.onAppStateChange("active");
    advance(RESUME_DEFERRED_WORK_MS - 1);
    expect(runs).toBe(0);
    // Face ID / Control Center bounce before the deferred run: still one run, after the app settles.
    runner.onAppStateChange("inactive");
    runner.onAppStateChange("active");
    runner.onAppStateChange("inactive");
    runner.onAppStateChange("active");
    advance(RESUME_DEFERRED_WORK_MS);
    expect(runs).toBe(1);
    expect(timers.size).toBe(0);
    // Leaving again before it runs cancels it.
    runner.onAppStateChange("active");
    runner.onAppStateChange("background");
    advance(60_000);
    expect(runs).toBe(1);
    expect(RESUME_DEFERRED_WORK_MS).toBeLessThanOrEqual(2_000);
    runner.dispose();
  });

  it("re-exports QUIET_RESUME_MS = 5_000 from @goat2/client-runtime/connection", () => {
    expect(QUIET_RESUME_MS).toBe(5_000);
    expect(QUIET_RESUME_MS).toBe(RUNTIME_QUIET_RESUME_MS);
    expect(MOBILE_LONG_BACKGROUND_AFTER_MS).toBe(10_000);
  });

  it.each([
    ["inactive without background", null, 5_000, null],
    ["background just under 10 s", 0, 9_999, "application-active-probe"],
    ["background of 10 s (fast 3s probe on active <= 2 sockets)", 0, 10_000, "application-active-long"],
    ["background of 10 minutes", 0, 600_000, "application-active-long"],
  ] as const)("%s", (_case, backgroundedAtMs, activeAtMs, expected) => {
    expect(mobileApplicationActiveWakeup(backgroundedAtMs, activeAtMs)).toBe(expected);
  });
});

describe("foreground handoff wakeups", () => {
  it("downgrades long resume to application-active-probe during foreground handoff", () => {
    expect(mobileApplicationActiveWakeup(20_000, 120_000, true)).toBe("application-active-probe");
    expect(mobileApplicationActiveWakeup(20_000, 120_000, false)).toBe("application-active-long");
  });
});

describe("selectActiveSocketsToProbe", () => {
  it("probes only active sockets capped at <= 2 even with 30 environments", () => {
    const thirtyHosts = Array.from({ length: 30 }, (_, idx) => `env-${idx + 1}`);
    expect(selectActiveSocketsToProbe(thirtyHosts)).toEqual(["env-1", "env-2"]);
    expect(selectActiveSocketsToProbe(["home", "home", "direct-1", "direct-2"])).toEqual([
      "home",
      "direct-1",
    ]);
    expect(selectActiveSocketsToProbe(["home"])).toEqual(["home"]);
    expect(selectActiveSocketsToProbe([])).toEqual([]);
  });
});

describe("detectForegroundClockJump", () => {
  it("detects >= 10s foreground jumps and ignores normal 2s ticks or backwards clocks", () => {
    expect(FOREGROUND_WAKE_WATCH_INTERVAL_MS).toBe(2_000);
    expect(FOREGROUND_CLOCK_JUMP_THRESHOLD_MS).toBe(10_000);
    expect(detectForegroundClockJump(1_000, 3_000)).toBe(false);
    expect(detectForegroundClockJump(1_000, 10_999)).toBe(false);
    expect(detectForegroundClockJump(10_000, 5_000)).toBe(false);
    expect(detectForegroundClockJump(1_000, 11_000)).toBe(true);
    expect(detectForegroundClockJump(1_000, 60_000)).toBe(true);
  });
});

describe("createNetworkPathChangeTracker", () => {
  it("emits on WIFI -> offline -> WIFI, CELLULAR -> offline -> CELLULAR, and interface switches without duplicate noise", () => {
    const tracker = createNetworkPathChangeTracker();
    tracker.seed({ isConnected: true, type: "WIFI" });

    // Redundant same-type online event does not fire.
    expect(tracker.record({ isConnected: true, type: "WIFI" })).toBe(false);
    // Going offline sets sawOffline without firing yet.
    expect(tracker.record({ isConnected: false, type: "NONE" })).toBe(false);
    // Reconnecting to the SAME interface type (WIFI) must fire!
    expect(tracker.record({ isConnected: true, type: "WIFI" })).toBe(true);
    // Subsequent steady-state WIFI stays quiet.
    expect(tracker.record({ isConnected: true, type: "WIFI" })).toBe(false);
    // Direct interface roam WIFI -> CELLULAR fires.
    expect(tracker.record({ isConnected: true, type: "CELLULAR" })).toBe(true);
    // CELLULAR -> offline -> CELLULAR also fires.
    expect(tracker.record({ isConnected: false, type: "NONE" })).toBe(false);
    expect(tracker.record({ isConnected: true, type: "CELLULAR" })).toBe(true);
  });

  it("maps Expo NetworkState to AccountRoom network states", () => {
    expect(mapNetworkStateToAccountRoomState({ isConnected: false, type: "NONE" })).toBe("offline");
    expect(mapNetworkStateToAccountRoomState({ isConnected: true, type: "WIFI" })).toBe("wifi");
    expect(mapNetworkStateToAccountRoomState({ isConnected: true, type: "CELLULAR" })).toBe(
      "cellular",
    );
    expect(mapNetworkStateToAccountRoomState({ isConnected: true, type: "VPN" })).toBe(
      "foreground",
    );
    expect(mapNetworkStateToAccountRoomState({ isConnected: undefined })).toBeNull();
  });
});
