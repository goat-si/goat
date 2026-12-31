import { describe, expect, it } from "vitest";
import type { LiveViewInputEvent } from "@goat2/contracts-rs";

import {
  negotiateRemoteBrowserFrameCap as negotiate,
  HD_LIVE_BROWSER_MAX_WIDTH,
  HD_LIVE_BROWSER_MID_WIDTH,
  LEGACY_LIVE_BROWSER_MAX_WIDTH,
} from "./remoteBrowserFrameCap";
import {
  buildDragRecoveryMouseUp,
  createLiveViewInputCoalescer,
} from "./remoteBrowserInputCoalescer";

describe("remoteBrowserInputCoalescer", () => {
  function createFakeRaf() {
    let nextId = 1;
    let queue: Array<{ id: number; cb: FrameRequestCallback }> = [];
    return {
      requestFrame: (cb: FrameRequestCallback) => {
        const id = nextId++;
        queue.push({ id, cb });
        return id;
      },
      cancelFrame: (id: number) => {
        queue = queue.filter((item) => item.id !== id);
      },
      pendingCount: () => queue.length,
      flushFrame: (ts = 16) => {
        const current = queue.splice(0);
        for (const item of current) item.cb(ts);
      },
    };
  }

  it("coalesces same-coord/same-sign/same-modifier wheel deltas into one rAF dispatch", () => {
    const raf = createFakeRaf();
    const sent: LiveViewInputEvent[] = [];
    const coalescer = createLiveViewInputCoalescer({
      dispatch: (ev) => sent.push(ev),
      requestFrame: raf.requestFrame,
      cancelFrame: raf.cancelFrame,
    });

    coalescer.enqueueWheel({ type: "wheel", x: 500, y: 300, deltaX: 0, deltaY: 40, modifiers: 0 });
    coalescer.enqueueWheel({ type: "wheel", x: 500, y: 300, deltaX: 10, deltaY: 60, modifiers: 0 });
    coalescer.enqueueWheel({ type: "wheel", x: 500, y: 300, deltaX: 5, deltaY: 20, modifiers: 0 });
    expect(sent).toHaveLength(0);
    expect(raf.pendingCount()).toBe(1);
    expect(coalescer.hasPending()).toBe(true);

    raf.flushFrame();
    expect(sent).toEqual([
      { type: "wheel", x: 500, y: 300, deltaX: 15, deltaY: 120, modifiers: 0 },
    ]);
    expect(coalescer.hasPending()).toBe(false);
  });

  it("flushes immediately on sign reversal, coordinate change, modifier change, or delta overflow", () => {
    const raf = createFakeRaf();
    const sent: LiveViewInputEvent[] = [];
    const coalescer = createLiveViewInputCoalescer({
      dispatch: (ev) => sent.push(ev),
      requestFrame: raf.requestFrame,
      cancelFrame: raf.cancelFrame,
    });

    // Sign flip
    coalescer.enqueueWheel({ type: "wheel", x: 100, y: 100, deltaX: 0, deltaY: 80, modifiers: 0 });
    coalescer.enqueueWheel({ type: "wheel", x: 100, y: 100, deltaX: 0, deltaY: -30, modifiers: 0 });
    expect(sent).toEqual([{ type: "wheel", x: 100, y: 100, deltaX: 0, deltaY: 80, modifiers: 0 }]);

    // Coordinate change
    coalescer.enqueueWheel({ type: "wheel", x: 200, y: 100, deltaX: 0, deltaY: -10, modifiers: 0 });
    expect(sent[1]).toEqual({ type: "wheel", x: 100, y: 100, deltaX: 0, deltaY: -30, modifiers: 0 });

    // Modifier change
    coalescer.enqueueWheel({ type: "wheel", x: 200, y: 100, deltaX: 0, deltaY: -15, modifiers: 2 });
    expect(sent[2]).toEqual({ type: "wheel", x: 200, y: 100, deltaX: 0, deltaY: -10, modifiers: 0 });

    // Overflow (> 32768)
    raf.flushFrame();
    sent.length = 0;
    coalescer.enqueueWheel({ type: "wheel", x: 10, y: 10, deltaX: 0, deltaY: 30_000, modifiers: 0 });
    coalescer.enqueueWheel({ type: "wheel", x: 10, y: 10, deltaX: 0, deltaY: 10_000, modifiers: 0 });
    expect(sent).toEqual([{ type: "wheel", x: 10, y: 10, deltaX: 0, deltaY: 30_000, modifiers: 0 }]);
    raf.flushFrame();
    expect(sent[1]).toEqual({ type: "wheel", x: 10, y: 10, deltaX: 0, deltaY: 10_000, modifiers: 0 });
  });

  it("coalesces non-drag pointer moves (latest-wins) and preserves causal ordering with wheel and flush/clear", () => {
    const raf = createFakeRaf();
    const sent: LiveViewInputEvent[] = [];
    const coalescer = createLiveViewInputCoalescer({
      dispatch: (ev) => sent.push(ev),
      requestFrame: raf.requestFrame,
      cancelFrame: raf.cancelFrame,
    });

    coalescer.enqueueMove({ type: "mouse", action: "move", x: 10, y: 10, button: "none", buttons: 0, clickCount: 0, modifiers: 0 });
    coalescer.enqueueMove({ type: "mouse", action: "move", x: 20, y: 25, button: "none", buttons: 0, clickCount: 0, modifiers: 0 });
    expect(sent).toHaveLength(0);

    // Wheel after move flushes move first so hover precedes scroll.
    coalescer.enqueueWheel({ type: "wheel", x: 20, y: 25, deltaX: 0, deltaY: 50, modifiers: 0 });
    expect(sent).toEqual([
      { type: "mouse", action: "move", x: 20, y: 25, button: "none", buttons: 0, clickCount: 0, modifiers: 0 },
    ]);

    // Manual flush dispatches pending wheel and cancels rAF.
    coalescer.flush();
    expect(sent[1]).toEqual({ type: "wheel", x: 20, y: 25, deltaX: 0, deltaY: 50, modifiers: 0 });
    expect(raf.pendingCount()).toBe(0);

    // Clear drops pending input without dispatching.
    coalescer.enqueueMove({ type: "mouse", action: "move", x: 99, y: 99, button: "none", buttons: 0, clickCount: 0, modifiers: 0 });
    coalescer.clear();
    expect(raf.pendingCount()).toBe(0);
    expect(sent).toHaveLength(2);
  });

  it("builds safe drag-recovery mouse-up events", () => {
    expect(
      buildDragRecoveryMouseUp(
        { pointerId: 7, button: "right", x: 120, y: 240, modifiers: 8 },
        null,
        0,
      ),
    ).toEqual({
      type: "mouse",
      action: "up",
      x: 120,
      y: 240,
      button: "right",
      buttons: 0,
      clickCount: 1,
      modifiers: 0,
    });
    expect(
      buildDragRecoveryMouseUp(
        { pointerId: 1, button: "none", x: 10, y: 20, modifiers: 0 },
        { x: 300, y: 400 },
        2,
      ),
    ).toEqual({
      type: "mouse",
      action: "up",
      x: 300,
      y: 400,
      button: "left",
      buttons: 0,
      clickCount: 1,
      modifiers: 2,
    });
  });
});

describe("negotiateRemoteBrowserFrameCap", () => {
  it("preserves backward-compatible 960px/125ms at 1x DPR and scales HD cleanly at 1.5x/2x within budgets", () => {
    const budget = { maxBytes: 256 * 1024, frameIntervalMs: 125 };
    const local = { displayDpr: 2, isRemote: false };
    const remote = { displayDpr: 2, isRemote: true };
    for (const [dpr, maxWidth, frameIntervalMs] of [[1, 960, 125], [1.5, 1440, 125], [2, 1920, 167]] as const) {
      const legacy = { ...budget, maxWidth, dpr, frameIntervalMs };
      expect(negotiate({ dpr })).toEqual(legacy);
      expect(negotiate(undefined, { displayDpr: dpr, isRemote: true })).toEqual(legacy);
      expect(negotiate(undefined, { displayDpr: dpr, isRemote: false })).toEqual({ ...legacy, maxFps: 45 });
    }
    expect(negotiate()).toEqual({ ...budget, dpr: 1, maxWidth: LEGACY_LIVE_BROWSER_MAX_WIDTH });
    const small = { maxBytes: 96 * 1024 };
    expect(negotiate({ ...small, dpr: 2 })).toEqual({
      ...budget, ...small, dpr: 2, maxWidth: LEGACY_LIVE_BROWSER_MAX_WIDTH,
    });
    expect(negotiate(small, local)).toEqual(negotiate({ ...small, dpr: 2 }));
    expect(negotiate({ maxFps: 24 }, local)).toMatchObject({ maxFps: 24, maxWidth: HD_LIVE_BROWSER_MAX_WIDTH });
    expect(negotiate({ maxFps: 4 }, local)).toMatchObject({ maxFps: 4, frameIntervalMs: 250 });
    for (const [maxFps, maxWidth, frameIntervalMs] of [
      [45, LEGACY_LIVE_BROWSER_MAX_WIDTH, 125],
      [10, LEGACY_LIVE_BROWSER_MAX_WIDTH, 125],
      [8, HD_LIVE_BROWSER_MID_WIDTH, 125],
      [4, HD_LIVE_BROWSER_MAX_WIDTH, 250],
    ] as const) {
      expect(negotiate({ maxFps }, remote)).toEqual({ ...budget, dpr: 2, maxWidth, frameIntervalMs });
      expect(negotiate({ dpr: 2, maxFps })).toMatchObject({ maxWidth, frameIntervalMs });
    }
  });
});
