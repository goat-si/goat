import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  createBackgroundThrottlingController,
  type BackgroundThrottlingWindowLike,
} from "./backgroundThrottling.ts";

function makeFakeWindow(initialThrottling = true) {
  let destroyed = false;
  let throttled = initialThrottling;
  let closedListener: (() => void) | undefined;
  let failNextSetError: Error | null = null;
  const calls: boolean[] = [];

  const window: BackgroundThrottlingWindowLike = {
    isDestroyed: () => destroyed,
    once: (event, listener) => {
      if (event === "closed") closedListener = listener;
    },
    webContents: {
      isDestroyed: () => destroyed,
      getBackgroundThrottling: () => throttled,
      setBackgroundThrottling: (allowed) => {
        calls.push(allowed);
        if (failNextSetError !== null) {
          const err = failNextSetError;
          failNextSetError = null;
          throw err;
        }
        throttled = allowed;
      },
    },
  };

  return {
    window,
    calls,
    isThrottled: () => throttled,
    failNextSet: (err: Error) => {
      failNextSetError = err;
    },
    close: () => {
      destroyed = true;
      closedListener?.();
    },
  };
}

describe("createBackgroundThrottlingController", () => {
  it("keeps throttling enabled by default and disables it only while holds are active", () => {
    const controller = createBackgroundThrottlingController();
    const win = makeFakeWindow(true);

    controller.attachWindow(win.window);
    assert.equal(controller.isUnthrottled(), false);
    assert.equal(controller.activeHoldCount(), 0);
    assert.deepEqual(win.calls, []);
    assert.equal(win.isThrottled(), true);

    const releaseFirst = controller.acquire("recording:tab-1");
    assert.equal(controller.isUnthrottled(), true);
    assert.equal(controller.activeHoldCount(), 1);
    assert.deepEqual(controller.activeHoldReasons(), ["recording:tab-1"]);
    assert.deepEqual(win.calls, [false]);
    assert.equal(win.isThrottled(), false);

    // Overlapping second hold does not re-issue setBackgroundThrottling(false)
    const releaseSecond = controller.acquire("screencast:tab-2");
    assert.equal(controller.activeHoldCount(), 2);
    assert.deepEqual(win.calls, [false]);

    // Releasing the first hold keeps throttling disabled while second is active
    releaseFirst();
    releaseFirst(); // idempotent
    assert.equal(controller.isUnthrottled(), true);
    assert.equal(controller.activeHoldCount(), 1);
    assert.deepEqual(win.calls, [false]);

    // Releasing the last hold restores background throttling immediately
    releaseSecond();
    assert.equal(controller.isUnthrottled(), false);
    assert.equal(controller.activeHoldCount(), 0);
    assert.deepEqual(win.calls, [false, true]);
    assert.equal(win.isThrottled(), true);
  });

  it("reconcile never re-enables throttling during an active hold and restores it when idle", () => {
    const controller = createBackgroundThrottlingController();
    const win = makeFakeWindow(true);
    controller.attachWindow(win.window);

    // Active hold: reconcile keeps throttling off
    const release = controller.acquire("recording:tab-1");
    assert.equal(win.isThrottled(), false);
    controller.reconcile(win.window);
    assert.equal(win.isThrottled(), false);
    assert.deepEqual(win.calls, [false]);

    // If something externally flipped throttling on while a hold is active, reconcile turns it off
    win.window.webContents.setBackgroundThrottling(true);
    controller.reconcile(win.window);
    assert.equal(win.isThrottled(), false);

    // Once released, reconcile ensures throttling stays on even if flipped off externally
    release();
    assert.equal(win.isThrottled(), true);
    win.window.webContents.setBackgroundThrottling(false);
    controller.reconcile(win.window);
    assert.equal(win.isThrottled(), true);
  });

  it("attaching a new window during an active hold immediately disables throttling and restores on release", () => {
    const controller = createBackgroundThrottlingController();
    const release = controller.acquire("recording:tab-1");

    const win = makeFakeWindow(true);
    controller.attachWindow(win.window);
    assert.deepEqual(win.calls, [false]);
    assert.equal(win.isThrottled(), false);

    release();
    assert.deepEqual(win.calls, [false, true]);
    assert.equal(win.isThrottled(), true);
  });

  it("rolls back a failed acquire and retries restore failures without leaking", () => {
    const logs: string[] = [];
    const controller = createBackgroundThrottlingController({
      restoreRetries: 2,
      log: (line) => logs.push(line),
    });
    const win = makeFakeWindow(true);
    controller.attachWindow(win.window);

    win.failNextSet(new Error("cannot unthrottle"));
    assert.throws(() => controller.acquire("recording:tab-1"), /cannot unthrottle/);
    assert.equal(controller.isUnthrottled(), false);
    assert.equal(controller.activeHoldCount(), 0);

    const release = controller.acquire("recording:tab-1");
    assert.equal(win.isThrottled(), false);

    win.failNextSet(new Error("transient restore error"));
    release();
    assert.equal(win.isThrottled(), true);
    assert.equal(controller.activeHoldCount(), 0);
    assert.deepEqual(logs, []);
  });

  it("cleans up closed windows and releaseAll clears every hold", () => {
    const controller = createBackgroundThrottlingController();
    const first = makeFakeWindow(true);
    const second = makeFakeWindow(true);
    controller.attachWindow(first.window);
    controller.attachWindow(second.window);

    controller.acquire("recording:1");
    controller.acquire("recording:2");
    assert.equal(first.isThrottled(), false);
    assert.equal(second.isThrottled(), false);

    first.close();
    controller.releaseAll();

    assert.equal(controller.activeHoldCount(), 0);
    assert.equal(second.isThrottled(), true);
    // Closed window received no post-close calls
    assert.deepEqual(first.calls, [false]);
    assert.deepEqual(second.calls, [false, true]);
  });
});
