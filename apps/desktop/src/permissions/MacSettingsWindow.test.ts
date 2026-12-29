import assert from "node:assert/strict";
import { it } from "node:test";
import { EventEmitter } from "node:events";
import type { spawn } from "node:child_process";
import { watchMacSettingsWindow } from "./MacSettingsWindow.ts";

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
