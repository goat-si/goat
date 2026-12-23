// @vitest-environment jsdom
// PRD Part 5-02 §2.5 MotionClock: the 20 s rest counts from the last motion delta (an animation starting, streamed
// markdown arriving) or user input, so a streaming answer keeps ambient motion alive; a hidden page or reduced motion
// never wakes and never asks for a display frame.
import { afterEach, describe, expect, it, vi } from "vitest";
import { createMotionController } from "./index.ts";

interface Timer {
  readonly dueAt: number;
  readonly fn: () => void;
}

function fakeTimers() {
  let now = 0;
  let nextId = 1;
  const timers = new Map<number, Timer>();
  return {
    scheduler: {
      now: () => now,
      setTimeout: (fn: () => void, delayMs: number) => {
        const id = nextId++;
        timers.set(id, { dueAt: now + Math.max(0, delayMs), fn });
        return id;
      },
      clearTimeout: (handle: unknown) => {
        if (typeof handle === "number") timers.delete(handle);
      },
    },
    advance(ms: number) {
      const target = now + ms;
      for (;;) {
        let next: [number, Timer] | undefined;
        for (const entry of timers) {
          if (entry[1].dueAt <= target && (next === undefined || entry[1].dueAt < next[1].dueAt)) next = entry;
        }
        if (next === undefined) break;
        timers.delete(next[0]);
        now = next[1].dueAt;
        next[1].fn();
      }
      now = target;
    },
  };
}

function animationStart(animationName: string) {
  const event = new Event("animationstart", { bubbles: true });
  Object.defineProperty(event, "animationName", { value: animationName });
  document.body.dispatchEvent(event);
}

/** An animationstart from `target`, the way the browser fires it when an element with a CSS animation mounts. */
function animationStartOn(target: Element, animationName: string) {
  const event = new Event("animationstart", { bubbles: true });
  Object.defineProperty(event, "animationName", { value: animationName });
  target.dispatchEvent(event);
}

/** A running indicator (spinner, pulsing dot): an element whose CSS animation loops forever. */
function mountInfiniteIndicator(animationName = "goat-mux-spin"): HTMLElement {
  const indicator = document.createElement("span");
  indicator.style.setProperty("animation-name", animationName);
  indicator.style.setProperty("animation-duration", "0.8s");
  indicator.style.setProperty("animation-iteration-count", "infinite");
  document.body.append(indicator);
  return indicator;
}

/** Timers plus a display-frame source the test flushes by hand (no real rAF loop). */
function fakeTimersWithFrames() {
  const timers = fakeTimers();
  const frames = new Map<number, (timeMs: number) => void>();
  let nextFrame = 1;
  let frameRequests = 0;
  return {
    ...timers,
    scheduler: {
      ...timers.scheduler,
      requestFrame: (callback: (timeMs: number) => void) => {
        frameRequests += 1;
        const id = nextFrame++;
        frames.set(id, callback);
        return id;
      },
      cancelFrame: (handle: unknown) => {
        if (typeof handle === "number") frames.delete(handle);
      },
    },
    flushFrame() {
      const pending = [...frames.values()];
      frames.clear();
      for (const callback of pending) callback(timers.scheduler.now());
    },
    frameRequests: () => frameRequests,
  };
}

class FakeCssAnimation {
  startTime: number | null = 1_234;
  readonly playState = "running";
  readonly animationName: string;
  private readonly iterations: number;
  constructor(animationName: string, iterations: number) {
    this.animationName = animationName;
    this.iterations = iterations;
  }
  get effect() {
    return { getTiming: () => ({ iterations: this.iterations }) };
  }
}

const resting = () => document.documentElement.getAttribute("data-motion-rest") === "true";
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.body.replaceChildren();
  document.documentElement.removeAttribute("data-reduced-motion");
  document.documentElement.removeAttribute("data-motion-rest");
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe("motion controller deltas", () => {
  it("stays awake while animations keep starting and rests 20 s after the last one", () => {
    const timers = fakeTimers();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    // A streaming answer: word fades start every few seconds, nobody touches the page.
    for (let i = 0; i < 8; i += 1) {
      timers.advance(5_000);
      animationStart("goat-word-reveal");
    }
    expect(resting()).toBe(false);

    timers.advance(19_999);
    expect(resting()).toBe(false);
    timers.advance(1);
    expect(resting()).toBe(true);

    animationStart("goat-word-reveal");
    expect(resting()).toBe(false);
  });

  it("rests 20 s after the last real delta although running indicators keep mounting and re-mounting", () => {
    const timers = fakeTimersWithFrames();
    const frames = vi.spyOn(window, "requestAnimationFrame");
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    // A bot keeps working: its spinner, active-work dot and terminal pulse re-mount every 2.5 s for a minute.
    for (let i = 0; i < 24; i += 1) {
      timers.advance(2_500);
      for (const name of ["goat-mux-spin", "bot-active-work-ring", "goat-terminals-pulse"]) {
        const indicator = mountInfiniteIndicator(name);
        animationStartOn(indicator, name);
        indicator.remove();
      }
      timers.flushFrame();
      // The rest window counts from the controller's start: infinite loops never move it.
      expect(resting()).toBe((i + 1) * 2_500 >= 20_000);
    }
    expect(resting()).toBe(true);
    expect(frames).not.toHaveBeenCalled();

    // A one-shot animation (a dialog opening, a word fading in) is still a real delta and wakes ambient motion.
    const oneShot = document.createElement("div");
    oneShot.style.setProperty("animation-name", "goat-popup-fade");
    oneShot.style.setProperty("animation-iteration-count", "1");
    document.body.append(oneShot);
    animationStartOn(oneShot, "goat-popup-fade");
    expect(resting()).toBe(false);

    // And the indicator mounting again afterwards does not hold the rest off.
    timers.advance(10_000);
    animationStartOn(mountInfiniteIndicator(), "goat-mux-spin");
    timers.advance(10_000);
    expect(resting()).toBe(true);
  });

  it("aligns started loops by scanning only their own elements, once per shared frame, never while resting", () => {
    vi.stubGlobal("CSSAnimation", FakeCssAnimation);
    const documentScan = vi.fn(() => [] as Animation[]);
    Object.defineProperty(document, "getAnimations", { value: documentScan, configurable: true });
    cleanups.push(() => {
      delete (document as { getAnimations?: unknown }).getAnimations;
    });
    const timers = fakeTimersWithFrames();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    const spinners = [0, 1, 2].map(() => {
      const element = mountInfiniteIndicator();
      const loop = new FakeCssAnimation("goat-mux-spin", Infinity);
      const scan = vi.fn(() => [loop]);
      Object.defineProperty(element, "getAnimations", { value: scan });
      return { element, loop, scan };
    });
    for (let burst = 0; burst < 10; burst += 1) {
      for (const { element } of spinners) animationStartOn(element, "goat-mux-spin");
    }
    expect(timers.frameRequests()).toBe(1);
    timers.flushFrame();
    for (const { loop, scan } of spinners) {
      expect(loop.startTime).toBe(0);
      expect(scan).toHaveBeenCalledTimes(1);
    }
    expect(documentScan).not.toHaveBeenCalled();

    // At rest a loop starting asks for no frame and scans nothing.
    timers.advance(20_000);
    expect(resting()).toBe(true);
    const requestsAtRest = timers.frameRequests();
    animationStartOn(spinners[0]!.element, "goat-mux-spin");
    expect(timers.frameRequests()).toBe(requestsAtRest);

    // Waking re-aligns every loop the rest paused, with one document scan in the next frame.
    controller.markActivity();
    timers.flushFrame();
    expect(documentScan).toHaveBeenCalledTimes(1);
    expect(spinners[0]!.scan).toHaveBeenCalledTimes(1);
  });

  it("never wakes reduced motion or asks it for a frame, whatever starts", () => {
    document.documentElement.setAttribute("data-reduced-motion", "true");
    const frames = vi.spyOn(window, "requestAnimationFrame");
    const timers = fakeTimers();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    for (let i = 0; i < 5; i += 1) {
      animationStart("goat-tool-pulse");
      timers.advance(1_000);
    }
    expect(controller.getSnapshot().state).toBe("paused");
    expect(frames).not.toHaveBeenCalled();
  });

  it("lets an unfocused window rest while text still streams, and wakes it when the person returns", () => {
    const focus = vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const timers = fakeTimers();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    for (let i = 0; i < 19; i += 1) {
      timers.advance(1_000);
      animationStart("goat-word-reveal");
      controller.markDelta();
    }
    expect(resting()).toBe(false);
    timers.advance(1_000);
    expect(resting()).toBe(true);
    controller.markDelta();
    animationStart("goat-word-reveal");
    expect(resting()).toBe(true);

    window.dispatchEvent(new Event("wheel"));
    expect(resting()).toBe(false);
    timers.advance(20_000);
    expect(resting()).toBe(true);
    focus.mockReturnValue(true);
    window.dispatchEvent(new Event("focus"));
    expect(resting()).toBe(false);
  });

  it("counts a browser tab inside the window as the window in use", () => {
    vi.spyOn(document, "hasFocus").mockReturnValue(false);
    const guest = document.createElement("webview");
    guest.tabIndex = 0;
    document.body.append(guest);
    cleanups.push(() => guest.remove());
    const timers = fakeTimers();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());
    guest.focus();
    timers.advance(15_000);
    controller.markDelta();
    timers.advance(15_000);
    expect(resting()).toBe(false);
    guest.blur();
    controller.markDelta();
    timers.advance(5_000);
    expect(resting()).toBe(true);
  });

  it("sets data-motion-rest immediately when the page becomes hidden and clears it when visible", () => {
    let visibility: DocumentVisibilityState = "visible";
    vi.spyOn(document, "visibilityState", "get").mockImplementation(() => visibility);
    const timers = fakeTimers();
    const controller = createMotionController({ doc: document, win: window, scheduler: timers.scheduler, idleFreezeMs: 20_000 });
    cleanups.push(() => controller.dispose());

    expect(resting()).toBe(false);
    visibility = "hidden";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(resting()).toBe(true);

    visibility = "visible";
    document.dispatchEvent(new Event("visibilitychange"));
    expect(resting()).toBe(false);
  });
});
