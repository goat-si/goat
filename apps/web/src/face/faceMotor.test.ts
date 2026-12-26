// @vitest-environment jsdom
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";
import { FaceMotor } from "./faceMotor.ts";
import { faceSheet, type FaceInks, type FacePicture } from "./faceWire.ts";

const INKS: FaceInks = {
  high: "#2B2D32",
  middle: "#121316",
  core: "#08090B",
  sheen: "rgb(255 255 255 / 0.06)",
  ground: "rgb(0 0 0 / 0.14)",
  eyes: "#FFFFFF",
  near: "#30333A",
  memberEyes: "#FFFFFF",
  edge: null,
};

const HERO_WORKING: FacePicture = {
  rig: "goat",
  color: null,
  seed: "motor-unit",
  size: 140,
  state: "working",
};

function makeFakeCanvas(): OffscreenCanvas {
  const ctx = {
    clearRect: vi.fn(),
    save: vi.fn(),
    restore: vi.fn(),
    translate: vi.fn(),
    scale: vi.fn(),
    rotate: vi.fn(),
    transform: vi.fn(),
    setTransform: vi.fn(),
    beginPath: vi.fn(),
    closePath: vi.fn(),
    moveTo: vi.fn(),
    lineTo: vi.fn(),
    bezierCurveTo: vi.fn(),
    quadraticCurveTo: vi.fn(),
    arc: vi.fn(),
    ellipse: vi.fn(),
    rect: vi.fn(),
    fill: vi.fn(),
    stroke: vi.fn(),
    clip: vi.fn(),
    createRadialGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
    createLinearGradient: vi.fn(() => ({ addColorStop: vi.fn() })),
    globalCompositeOperation: "source-over",
    globalAlpha: 1,
    fillStyle: "",
    strokeStyle: "",
    lineWidth: 1,
    lineCap: "round",
    lineJoin: "round",
    filter: "none",
  };
  return {
    width: 200,
    height: 200,
    oncontextlost: null,
    oncontextrestored: null,
    getContext: vi.fn(() => ctx),
  } as unknown as OffscreenCanvas;
}

describe("FaceMotor 30fps cap & zero 120Hz rAF spin (P0-6)", () => {
  let now = 1000;
  let nextRafId = 1;
  let rafQueue: Map<number, FrameRequestCallback>;
  let rafCount = 0;

  beforeEach(() => {
    vi.useFakeTimers();
    now = 1000;
    nextRafId = 1;
    rafCount = 0;
    rafQueue = new Map();
    vi.spyOn(performance, "now").mockImplementation(() => now);
    vi.stubGlobal("Path2D", class FakePath2D {
      constructor(_d?: string) {}
    });
    vi.stubGlobal("requestAnimationFrame", (cb: FrameRequestCallback) => {
      rafCount += 1;
      const id = nextRafId++;
      rafQueue.set(id, cb);
      return id;
    });
    vi.stubGlobal("cancelAnimationFrame", (id: number) => {
      rafQueue.delete(id);
    });
  });

  afterEach(() => {
    vi.useRealTimers();
    vi.restoreAllMocks();
    vi.unstubAllGlobals();
  });

  function flushOneRaf(dtMs: number): void {
    now += dtMs;
    const entries = [...rafQueue.entries()];
    rafQueue.clear();
    for (const [, cb] of entries) cb(now);
  }

  it("caps hero face ticks to <=30fps using timers instead of spinning rAF at 120Hz", () => {
    const canvas = makeFakeCanvas();
    const sheet = faceSheet(HERO_WORKING.size, 1);
    const motor = new FaceMotor(canvas, HERO_WORKING, INKS, sheet, () => {}, () => {}, () => {});

    // Flush the 2 opening rAF frames.
    flushOneRaf(8.33);
    flushOneRaf(8.33);
    rafCount = 0;

    // Simulate 1 second of 120Hz ProMotion vsyncs (8.33ms per frame).
    for (let i = 0; i < 120; i += 1) {
      now += 8.333;
      vi.advanceTimersByTime(8.333);
      const entries = [...rafQueue.entries()];
      rafQueue.clear();
      for (const [, cb] of entries) cb(now);
    }

    // Must NOT spin at 120Hz or 60Hz — capped at <= 30fps!
    expect(rafCount).toBeLessThanOrEqual(34);
    expect(rafCount).toBeGreaterThanOrEqual(20);
    motor.stop();
  });

  it("never schedules rAF immediately on an early frame (120Hz ProMotion skip uses timer)", () => {
    const canvas = makeFakeCanvas();
    const sheet = faceSheet(HERO_WORKING.size, 1);
    const motor = new FaceMotor(canvas, HERO_WORKING, INKS, sheet, () => {}, () => {}, () => {});
    flushOneRaf(8);
    flushOneRaf(8);
    // Opening frames requested one tick rAF. Trigger it only 8ms later (early for 30fps).
    flushOneRaf(8);
    // Must wait via timer, NOT immediately queue another rAF!
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(1);
    motor.stop();
  });

  it("schedules zero rAF/timers for a still face (fps === 0) and halts when shrunk to still", () => {
    const canvas = makeFakeCanvas();
    const stillPic: FacePicture = { ...HERO_WORKING, size: 16 };
    const sheet = faceSheet(stillPic.size, 1);
    const motor = new FaceMotor(canvas, stillPic, INKS, sheet, () => {}, () => {}, () => {});
    flushOneRaf(16);
    flushOneRaf(16);
    flushOneRaf(40);
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);

    // Grow to hero -> starts ticking; shrink back to still -> halts immediately.
    motor.update(HERO_WORKING, INKS, faceSheet(HERO_WORKING.size, 1));
    expect(rafQueue.size + vi.getTimerCount()).toBeGreaterThan(0);
    motor.update(stillPic, INKS, sheet);
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
    motor.stop();
  });

  it("halts immediately on pause(true) even before begun, and never reschedules after stop()", () => {
    const canvas = makeFakeCanvas();
    const sheet = faceSheet(HERO_WORKING.size, 1);
    const motor = new FaceMotor(canvas, HERO_WORKING, INKS, sheet, () => {}, () => {}, () => {});
    expect(rafQueue.size).toBe(1);
    motor.pause(true);
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);

    motor.pause(false);
    expect(rafQueue.size).toBe(1);
    flushOneRaf(16);
    flushOneRaf(16);
    motor.stop();
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);

    // After stop(), pause(false) / input() / update() must not schedule anything.
    motor.pause(false);
    motor.input(["tap"]);
    motor.update(HERO_WORKING, INKS, sheet);
    expect(rafQueue.size).toBe(0);
    expect(vi.getTimerCount()).toBe(0);
  });
});
