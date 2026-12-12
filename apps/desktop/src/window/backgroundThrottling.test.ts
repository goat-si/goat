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
  const contents: BackgroundThrottlingWebContentsLike = {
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
  };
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

describe("holdBackgroundThrottlingOff", () => {
  it("keeps throttling off while frame-capture and thread-popouts overlap, until every reason releases", () => {
    const wc = makeFakeContents();

    holdBackgroundThrottlingOff(wc.contents, "frame-capture", true);
    holdBackgroundThrottlingOff(wc.contents, "thread-popouts", true);
    assert.equal(wc.isThrottled(), false);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), ["frame-capture", "thread-popouts"]);

    // Ending the capture leaves the popouts' hold in force.
    holdBackgroundThrottlingOff(wc.contents, "frame-capture", false);
    assert.equal(wc.isThrottled(), false);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), ["thread-popouts"]);

    holdBackgroundThrottlingOff(wc.contents, "thread-popouts", false);
    assert.equal(wc.isThrottled(), true);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), []);
    assert.equal(wc.calls.at(-1), true);
  });

  it("counts a reason once however often it is held, and releasing it once ends it", () => {
    const wc = makeFakeContents();
    holdBackgroundThrottlingOff(wc.contents, "phone-live-view", true);
    holdBackgroundThrottlingOff(wc.contents, "phone-live-view", true);
    holdBackgroundThrottlingOff(wc.contents, "cua-stage", true);
    holdBackgroundThrottlingOff(wc.contents, "phone-live-view", false);
    assert.deepEqual(backgroundThrottlingHoldReasons(wc.contents), ["cua-stage"]);
    assert.equal(wc.isThrottled(), false);
    holdBackgroundThrottlingOff(wc.contents, "cua-stage", false);
    assert.equal(wc.isThrottled(), true);
  });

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
    const main = makeFakeWindow(true);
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
    const main = makeFakeWindow(true);
    controller.attachWindow(main.window);
    controller.acquire("recording:tab-1");
    holdBackgroundThrottlingOff(main.window.webContents, "thread-popouts", true);
    controller.releaseAll();
    assert.equal(main.isThrottled(), false);
    assert.deepEqual(backgroundThrottlingHoldReasons(main.window.webContents), ["thread-popouts"]);
  });

  it("reconcile leaves a window it never attached alone (a popout revealed during a capture)", () => {
    const controller = createBackgroundThrottlingController();
    const main = makeFakeWindow(true);
    const popout = makeFakeWindow(true);
    controller.attachWindow(main.window);
    const release = controller.acquire("preview-frame-capture");
    controller.reconcile(popout.window);
    assert.deepEqual(popout.calls, []);
    assert.equal(popout.isThrottled(), true);
    release();
  });
});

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
