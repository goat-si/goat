// Adapted from GOAT 1 apps/desktop/src/permissions/MacSettingsWindow.test.ts @ 916b5ccc1b2.
import assert from "node:assert/strict";
import { it } from "node:test";
import { EventEmitter } from "node:events";
import type { spawn } from "node:child_process";
import { settingsHelperBounds, watchMacSettingsWindow } from "./MacSettingsWindow.ts";

it("places the helper below Settings when space permits", () => {
  const bounds = settingsHelperBounds({ x: 300, y: 100, width: 740, height: 600, frontmost: true }, { x: 0, y: 0, width: 1600, height: 1000 });
  assert.deepEqual(bounds, { x: 498, y: 708, width: 560, height: 140 });
});

it("keeps the bottom controls uncovered on every placement", () => {
  const work = { x: 0, y: 33, width: 1512, height: 949 };
  for (const [settings, side] of [
    [{ x: 300, y: 100, width: 740, height: 600 }, "below"],
    [{ x: 100, y: 100, width: 740, height: 820 }, "right"],
    [{ x: 760, y: 100, width: 740, height: 820 }, "left"],
    [{ x: 316, y: 103, width: 740, height: 821 }, "inside"],
  ] as const) {
    const p = settingsHelperBounds({ ...settings, frontmost: true }, work);
    const actual = p.y >= settings.y + settings.height ? "below" : p.x >= settings.x + settings.width ? "right" : p.x + p.width <= settings.x ? "left" : "inside";
    assert.equal(actual, side);
    assert.ok(!(p.x < settings.x + settings.width && p.x + p.width > settings.x && p.y < settings.y + settings.height && p.y + p.height > settings.y + settings.height - 100));
    assert.ok(p.x >= work.x && p.y >= work.y && p.x + p.width <= work.x + work.width && p.y + p.height <= work.y + work.height);
  }
});

it("decodes partial watcher lines and distinguishes malformed data from a closed window", () => {
  const stdout = Object.assign(new EventEmitter(), { setEncoding: () => {} });
  let killed = false;
  const child = Object.assign(new EventEmitter(), { stdout, kill: () => { killed = true; } });
  const changed: unknown[] = []; let unavailable = 0;
  const stop = watchMacSettingsWindow(value => changed.push(value), () => { unavailable++; }, (() => child) as unknown as typeof spawn);
  const state = { x: 10, y: 20, width: 723, height: 719, frontmost: true };
  const line = JSON.stringify(state); stdout.emit("data", line.slice(0, 8)); assert.equal(changed.length, 0);
  stdout.emit("data", line.slice(8) + "\nnull\n{bad}\n");
  assert.deepEqual(changed, [state, null]); assert.equal(unavailable, 1);
  child.emit("error", new Error("spawn failed")); assert.equal(unavailable, 2);
  stop(); assert.equal(killed, true); child.emit("exit"); assert.equal(unavailable, 2);
});
