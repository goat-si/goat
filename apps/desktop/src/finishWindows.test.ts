import assert from "node:assert/strict";
import { it } from "node:test";
import { finishWindows } from "./finishWindows.ts";

it("does not wait for good for a window that never answers", async (test) => {
  test.mock.timers.enable({ apis: ["setTimeout"] });
  const window = { isDestroyed: () => false, executeJavaScript: () => new Promise<never>(() => {}) };
  let isDone = false;
  let asked = 0;
  const healthy = { isDestroyed: () => false, executeJavaScript: async () => { asked += 1; } };
  const done = finishWindows([window, healthy]).then(() => { isDone = true; });
  test.mock.timers.tick(4_499);
  await new Promise((resolve) => setImmediate(resolve));
  assert.equal(isDone, false);
  test.mock.timers.tick(1);
  await done;
  // Right after it only the window that answers is asked again.
  await finishWindows([window, healthy]);
  assert.equal(asked, 2);
});
