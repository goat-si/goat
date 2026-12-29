import assert from "node:assert/strict";
import { describe, it } from "node:test";
import {
  backgroundThrottlingHoldReasons,
  createBackgroundThrottlingController,
  forgetBackgroundThrottlingHold,
  holdBackgroundThrottlingOff,
  type BackgroundThrottlingWebContentsLike,
  type BackgroundThrottlingWindowLike,
} from "./backgroundThrottling.ts";

function makeFakeContents() {
  let destroyed = false;
  let throttled = true;
  let failNextSetError: Error | null = null;
  const calls: boolean[] = [];
  const contents = {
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
  } satisfies BackgroundThrottlingWebContentsLike;
  return {
    contents,
    calls,
    isThrottled: () => throttled,
    destroy: () => {
      destroyed = true;
    },
    failNextSet: (err: Error) => {
      failNextSetError = err;
    },
  };
}

function makeFakeWindow() {
  const wc = makeFakeContents();
  let closedListener: (() => void) | undefined;
  const window: BackgroundThrottlingWindowLike = {
    isDestroyed: wc.contents.isDestroyed,
    once: (event, listener) => {
      if (event === "closed") closedListener = listener;
    },
    webContents: wc.contents,
  };
  return {
    ...wc, window,
    close() {
      wc.destroy();
      closedListener?.();
    },
  };
}

describe("holdBackgroundThrottlingOff", () => {
  it("never touches destroyed web contents and forgets their reasons", () => {
    const wc = makeFakeContents();
    holdBackgroundThrottlingOff(wc.contents, "thread-popouts", true);
    const callsBefore = wc.calls.length;
    wc.destroy();

    assert.doesNotThrow(() => holdBackgroundThrottlingOff(wc.contents, "frame-capture", true));
    assert.doesNotThrow(() => holdBackgroundThrottlingOff(wc.contents, "thread-popouts", false));
    assert.equal(wc.calls.length, callsBefore);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), []);
  });

  it("rolls back a reason whose unthrottle call failed", () => {
    const wc = makeFakeContents();
    wc.failNextSet(new Error("renderer gone"));
    assert.throws(() => holdBackgroundThrottlingOff(wc.contents, "frame-capture", true), /renderer gone/);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), []);
    assert.equal(wc.isThrottled(), true);
  });

  it("forgets a capture's reason without throttling a tab another owner keeps awake", () => {
    const wc = makeFakeContents();
    holdBackgroundThrottlingOff(wc.contents, "frame-capture", true);
    forgetBackgroundThrottlingHold(wc.contents, "frame-capture");
    assert.equal(wc.isThrottled(), false, "the stay-awake owner keeps it running");
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), []);
    // A later reason starts from what is really held: its release throttles the tab again.
    holdBackgroundThrottlingOff(wc.contents, "cua-stage", true);
    holdBackgroundThrottlingOff(wc.contents, "cua-stage", false);
    assert.equal(wc.isThrottled(), true);
  });

  it("a frame-capture controller release leaves the main window unthrottled while thread popouts hold it", () => {
    const controller = createBackgroundThrottlingController();
    const main = makeFakeWindow();
    controller.attachWindow(main.window);

    const releaseCapture = controller.acquire("preview-frame-capture");
    holdBackgroundThrottlingOff(main.window.webContents, "thread-popouts", true);
    releaseCapture();
    assert.equal(main.isThrottled(), false, "closing the screencast must not throttle the window popouts rely on");

    // Revealing the window reconciles without undoing the popouts' hold.
    main.window.webContents.setBackgroundThrottling(true);
    controller.reconcile(main.window);
    assert.equal(main.isThrottled(), false);

    holdBackgroundThrottlingOff(main.window.webContents, "thread-popouts", false);
    assert.equal(main.isThrottled(), true);
    controller.reconcile(main.window);
    assert.equal(main.isThrottled(), true);
  });

  it("releaseAll on quit keeps the thread-popouts hold until the popouts release it", () => {
    const controller = createBackgroundThrottlingController();
    const main = makeFakeWindow();
    controller.attachWindow(main.window);
    controller.acquire("recording:tab-1");
    holdBackgroundThrottlingOff(main.window.webContents, "thread-popouts", true);
    controller.releaseAll();
    assert.equal(main.isThrottled(), false);
    assert.deepEqual(backgroundThrottlingHoldReasons(main.window.webContents), ["thread-popouts"]);
  });
});

describe("createBackgroundThrottlingController", () => {
  it("reconcile never re-enables throttling during an active hold and restores it when idle", () => {
    const controller = createBackgroundThrottlingController();
    const win = makeFakeWindow();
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

    const win = makeFakeWindow();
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
    const win = makeFakeWindow();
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
    const first = makeFakeWindow();
    const second = makeFakeWindow();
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
