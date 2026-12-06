import assert from "node:assert/strict";
import { describe, it } from "node:test";

import {
  SESSION_LOCK_REASONS,
  formatSessionLockSummary,
  resolvePowerMonitorLockCapabilities,
  type SessionLockSnapshot,
  makeSessionLockGuard,
} from "./sessionLockGuard.ts";

function makeFakePowerMonitor() {
  const listeners = new Map<string, Set<() => void>>();
  return {
    on: (event: string, listener: () => void) => {
      const set = listeners.get(event) ?? new Set<() => void>();
      set.add(listener);
      listeners.set(event, set);
    },
    removeListener: (event: string, listener: () => void) => {
      listeners.get(event)?.delete(listener);
    },
    emit: (event: string) => {
      for (const listener of listeners.get(event) ?? []) listener();
    },
  };
}

describe("sessionLockGuard", () => {
  it("pauses on lock-screen and resumes on unlock-screen while watching", () => {
    const paused: Array<SessionLockSnapshot> = [];
    const resumed: Array<SessionLockSnapshot> = [];
    const guard = makeSessionLockGuard({
      onPause: (snap) => paused.push(snap),
      onResume: (snap) => resumed.push(snap),
    });
    const power = makeFakePowerMonitor();
    const detach = guard.attachPowerMonitor(power);

    guard.setWatching(true);
    power.emit("lock-screen");
    power.emit("lock-screen");
    assert.equal(paused.length, 1);
    assert.deepEqual(paused[0], {
      locked: true,
      reasons: ["screen_locked"],
      watching: true,
      transition: "paused",
      changedReason: "screen_locked",
    });

    power.emit("unlock-screen");
    power.emit("unlock-screen");
    assert.equal(resumed.length, 1);
    assert.deepEqual(resumed[0], {
      locked: false,
      reasons: [],
      watching: true,
      transition: "resumed",
      changedReason: "screen_locked",
    });

    detach();
    power.emit("lock-screen");
    assert.equal(guard.snapshot().locked, false);
    assert.equal(paused.length, 1);
  });

  it("keeps the session paused across overlapping suspend and screen-lock reasons until all clear", () => {
    const paused: Array<SessionLockSnapshot> = [];
    const resumed: Array<SessionLockSnapshot> = [];
    const guard = makeSessionLockGuard({
      onPause: (snap) => paused.push(snap),
      onResume: (snap) => resumed.push(snap),
    });
    const power = makeFakePowerMonitor();
    guard.attachPowerMonitor(power);
    guard.setWatching(true);

    power.emit("suspend");
    power.emit("lock-screen");
    assert.equal(paused.length, 1);
    assert.deepEqual(guard.snapshot().reasons, ["screen_locked", "system_suspended"]);

    power.emit("resume");
    assert.equal(resumed.length, 0);
    assert.equal(guard.snapshot().locked, true);
    assert.deepEqual(guard.snapshot().reasons, ["screen_locked"]);

    power.emit("unlock-screen");
    assert.equal(resumed.length, 1);
    assert.equal(guard.snapshot().locked, false);
  });

  it("pauses on user-did-resign-active and resumes on user-did-become-active", () => {
    const paused: Array<SessionLockSnapshot> = [];
    const resumed: Array<SessionLockSnapshot> = [];
    const guard = makeSessionLockGuard({
      onPause: (snap) => paused.push(snap),
      onResume: (snap) => resumed.push(snap),
    });
    const power = makeFakePowerMonitor();
    guard.attachPowerMonitor(power);
    guard.setWatching(true);

    power.emit("user-did-resign-active");
    assert.equal(paused.length, 1);
    assert.deepEqual(paused[0]?.reasons, ["session_deactivated"]);

    power.emit("user-did-become-active");
    assert.equal(resumed.length, 1);
    assert.equal(guard.snapshot().locked, false);
  });

  it("fires onPause immediately when setWatching(true) starts on an already locked host and preserves lock state across watch toggles", () => {
    const paused: Array<SessionLockSnapshot> = [];
    const resumed: Array<SessionLockSnapshot> = [];
    const guard = makeSessionLockGuard({
      onPause: (snap) => paused.push(snap),
      onResume: (snap) => resumed.push(snap),
    });

    guard.reportReason("screen_locked", true);
    assert.equal(paused.length, 0);

    guard.setWatching(true);
    assert.equal(paused.length, 1);
    assert.equal(paused[0]?.transition, "paused");

    guard.setWatching(false);
    assert.equal(resumed.length, 0);
    assert.equal(guard.snapshot().locked, true);

    guard.setWatching(true);
    assert.equal(paused.length, 2);

    guard.reset();
    assert.deepEqual(guard.snapshot(), {
      locked: false,
      reasons: [],
      watching: false,
      transition: "initial",
    });
  });

  it("reconciles polled Windows desktop and readiness blocker facts in canonical reason order", () => {
    const paused: Array<SessionLockSnapshot> = [];
    const resumed: Array<SessionLockSnapshot> = [];
    const guard = makeSessionLockGuard({
      onPause: (snap) => paused.push(snap),
      onResume: (snap) => resumed.push(snap),
    });
    guard.setWatching(true);

    const lockedSnap = guard.reportPoll({
      inputDesktop: "Winlogon",
      connectState: "disconnected",
      interactiveSession: false,
      screensaverActive: true,
      systemSuspended: true,
    });
    assert.deepEqual(lockedSnap.reasons, SESSION_LOCK_REASONS);
    assert.equal(paused.length, 1);

    guard.reportPoll({
      blockers: ["screenLocked"],
      screensaverActive: false,
      systemSuspended: false,
    });
    assert.deepEqual(guard.snapshot().reasons, ["screen_locked"]);
    assert.equal(resumed.length, 0);

    guard.reportPoll({
      blockers: [],
    });
    assert.equal(guard.snapshot().locked, false);
    assert.equal(resumed.length, 1);
  });

  it("WL-109: attaches cross-OS powerMonitor events cleanly on Windows/Linux, maps idleState polls, and formats lock summaries", () => {
    const winCaps = resolvePowerMonitorLockCapabilities("win32");
    assert.equal(winCaps.lockScreenEvents, true);
    assert.equal(winCaps.sessionSwitchEvents, false);
    assert.equal(winCaps.idleStatePollingFallback, true);

    const linuxCaps = resolvePowerMonitorLockCapabilities("linux");
    assert.equal(linuxCaps.lockScreenEvents, true);
    assert.equal(linuxCaps.sessionSwitchEvents, false);
    assert.equal(linuxCaps.idleStatePollingFallback, true);

    const subscribedEvents: string[] = [];
    const power = makeFakePowerMonitor();
    const wrappedPower = {
      ...power,
      on: (event: string, listener: () => void) => {
        subscribedEvents.push(event);
        power.on(event, listener);
      },
    };
    const guard = makeSessionLockGuard();
    const detach = guard.attachPowerMonitor(wrappedPower, { platform: "linux" });
    assert.deepEqual(subscribedEvents.sort(), ["lock-screen", "resume", "suspend", "unlock-screen"]);

    guard.setWatching(true);
    assert.equal(formatSessionLockSummary(guard.snapshot()), "Unlocked");

    // Linux/Windows idleState poll transitions locked -> unlocked while ignoring "unknown"
    guard.reportPoll({ idleState: "unknown" });
    assert.equal(guard.snapshot().locked, false);

    guard.reportPoll({ idleState: "locked" });
    assert.equal(guard.snapshot().locked, true);
    assert.deepEqual(guard.snapshot().reasons, ["screen_locked"]);
    assert.equal(formatSessionLockSummary(guard.snapshot()), "Screen locked");

    guard.reportPoll({ idleState: "active" });
    assert.equal(guard.snapshot().locked, false);
    assert.equal(formatSessionLockSummary(guard.snapshot()), "Unlocked");

    // PowerMonitor lock-screen / unlock-screen still work on Windows/Linux
    power.emit("lock-screen");
    assert.equal(guard.snapshot().locked, true);
    power.emit("unlock-screen");
    assert.equal(guard.snapshot().locked, false);

    detach();
  });
});
