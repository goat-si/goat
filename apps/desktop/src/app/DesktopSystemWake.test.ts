// Adapted from apps/desktop/src/app/DesktopSystemWake.ts:39-69 @ 916b5ccc1b2.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import {
  installDesktopSystemWake,
  type SessionLockMonitorEvent,
  type SystemWakeEvent,
} from "./DesktopSystemWake.ts";

it("reports sleep duration and deduplicates only resumes without another suspend", () => {
  const monitor = new EventEmitter();
  let now = 100;
  const events: SystemWakeEvent[] = [];
  const dispose = installDesktopSystemWake(monitor, () => now, (event) => events.push(event));
  monitor.emit("suspend");
  now = 1100; monitor.emit("resume");
  now = 1200; monitor.emit("resume");
  monitor.emit("unlock-screen");
  monitor.emit("suspend");
  now = 900; monitor.emit("resume");
  assert.deepEqual(events, [
    { reason: "suspend", asleepMs: null },
    { reason: "resume", asleepMs: 1000 },
    { reason: "unlock-screen", asleepMs: null },
    { reason: "suspend", asleepMs: null },
    { reason: "resume", asleepMs: 0 },
  ]);
  dispose(); monitor.emit("resume");
  assert.equal(events.length, 5);
});

it("forwards lock-screen and user-switch transitions to onSessionLockChange and detaches cleanly", () => {
  const monitor = new EventEmitter();
  let now = 1000;
  const wakeEvents: SystemWakeEvent[] = [];
  const lockEvents: SessionLockMonitorEvent[] = [];
  const dispose = installDesktopSystemWake(
    monitor,
    () => now,
    (event) => wakeEvents.push(event),
    { onSessionLockChange: (event) => lockEvents.push(event) },
  );

  monitor.emit("lock-screen");
  monitor.emit("user-did-resign-active");
  monitor.emit("suspend");
  now = 2500;
  monitor.emit("resume");
  monitor.emit("user-did-become-active");
  monitor.emit("unlock-screen");

  assert.deepEqual(wakeEvents, [
    { reason: "suspend", asleepMs: null },
    { reason: "resume", asleepMs: 1500 },
    { reason: "unlock-screen", asleepMs: null },
  ]);
  assert.deepEqual(lockEvents, [
    "lock-screen",
    "user-did-resign-active",
    "suspend",
    "resume",
    "user-did-become-active",
    "unlock-screen",
  ]);

  dispose();
  monitor.emit("lock-screen");
  monitor.emit("user-did-resign-active");
  monitor.emit("user-did-become-active");
  assert.equal(lockEvents.length, 6);
});
