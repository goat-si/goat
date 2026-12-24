import { test } from "node:test";
import { strict as assert } from "node:assert";
import { createReadySnooze } from "./readySnooze.ts";

test("snooze is versioned, expires once, and disposal cancels the timer", () => {
  let now = 100;
  let callback: (() => void) | undefined;
  let notifications = 0;
  const snooze = createReadySnooze({ now: () => now, setTimer: (fn) => { callback = fn; return 1; }, clearTimer: () => { callback = undefined; }, notify: () => { notifications++; } });
  assert.deepEqual(snooze.snooze("1"), { version: "1", untilMs: 86_400_100 });
  assert.equal(snooze.get()?.version, "1");
  assert.equal(notifications, 1);
  now += 86_400_000;
  callback?.();
  assert.equal(snooze.get(), null);
  assert.equal(notifications, 2);
  snooze.snooze("2");
  snooze.dispose();
  assert.equal(callback, undefined);
});
