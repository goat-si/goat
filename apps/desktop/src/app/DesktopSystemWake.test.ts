// Adapted from apps/desktop/src/app/DesktopSystemWake.ts:39-69 @ 916b5ccc1b2.
import assert from "node:assert/strict";
import { EventEmitter } from "node:events";
import { it } from "node:test";
import { installDesktopSystemWake, type SystemWakeEvent } from "./DesktopSystemWake.ts";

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
