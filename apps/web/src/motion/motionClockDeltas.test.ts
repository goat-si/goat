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

const resting = () => document.documentElement.getAttribute("data-motion-rest") === "true";
const cleanups: Array<() => void> = [];

afterEach(() => {
  for (const cleanup of cleanups.splice(0)) cleanup();
  document.documentElement.removeAttribute("data-reduced-motion");
  document.documentElement.removeAttribute("data-motion-rest");
  vi.restoreAllMocks();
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
