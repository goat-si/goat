import { describe, expect, it } from "vitest";
import {
  deriveLiveVoiceOrbState,
  formatLiveVoiceElapsed,
  LiveVoiceHeldWorkQueue,
} from "./liveVoiceStateMachine.ts";
import {
  clampOrbPosition,
  defaultDockedOrbPosition,
  nudgeOrbPosition,
} from "./orbPosition.ts";

describe("deriveLiveVoiceOrbState", () => {
  it("follows exhaustive precedence across all 7 visual states", () => {
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "idle",
        muted: false,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0,
      }),
    ).toBeNull();
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "closed",
        muted: false,
        vadActive: true,
        inputLevel: 0.9,
        outputLevel: 0.9,
      }),
    ).toBeNull();
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "error",
        muted: true,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0.5,
      }),
    ).toBe("error");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "connecting",
        muted: false,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0,
      }),
    ).toBe("connecting");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "speaking",
        muted: true,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0.3,
      }),
    ).toBe("muted");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "speaking",
        muted: false,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0.3,
      }),
    ).toBe("assistant_speaking");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "thinking",
        muted: false,
        vadActive: true,
        inputLevel: 0.3,
        outputLevel: 0,
      }),
    ).toBe("user_speaking");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "listening",
        muted: true,
        vadActive: true,
        inputLevel: 0.6,
        outputLevel: 0,
      }),
    ).toBe("muted");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "thinking",
        muted: false,
        vadActive: false,
        inputLevel: 0,
        outputLevel: 0,
      }),
    ).toBe("thinking");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "listening",
        muted: false,
        vadActive: true,
        inputLevel: 0.02,
        outputLevel: 0,
      }),
    ).toBe("user_speaking");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "listening",
        muted: false,
        vadActive: false,
        inputLevel: 0.25,
        outputLevel: 0,
      }),
    ).toBe("user_speaking");
    expect(
      deriveLiveVoiceOrbState({
        sessionState: "interrupted",
        muted: false,
        vadActive: false,
        inputLevel: 0.01,
        outputLevel: 0,
      }),
    ).toBe("listening");
  });

  it("formats elapsed call duration in MM:SS", () => {
    expect(formatLiveVoiceElapsed(null, 5000)).toBe("00:00");
    expect(formatLiveVoiceElapsed(10_000, 10_000)).toBe("00:00");
    expect(formatLiveVoiceElapsed(10_000, 94_000)).toBe("01:24");
  });
});

describe("LiveVoiceHeldWorkQueue", () => {
  it("gates announcements until mic is quiet >= 400ms and re-queues at head if barge-in happens at 0ms", () => {
    const queue = new LiveVoiceHeldWorkQueue();
    queue.enqueue({ id: "w1", summary: "Tests passed", createdAtMs: 1 });
    queue.enqueue({ id: "w2", summary: "PR ready", createdAtMs: 2 });

    expect(queue.takeWhenLineIdle(200, true)).toBeNull();
    expect(queue.takeWhenLineIdle(600, false)).toBeNull();

    const taken = queue.takeWhenLineIdle(500, true);
    expect(taken?.id).toBe("w1");

    // Interrupted before user heard anything -> re-queued at head.
    expect(queue.settleInFlight(0)).toBe(true);
    const retaken = queue.takeWhenLineIdle(500, true);
    expect(retaken?.id).toBe("w1");

    // Heard > 0ms -> consumed permanently.
    expect(queue.settleInFlight(650)).toBe(false);
    expect(queue.takeWhenLineIdle(500, true)?.id).toBe("w2");
  });
});

describe("orbPosition", () => {
  const bounds = { viewportWidth: 1280, viewportHeight: 800, topbarHeight: 40, safeMargin: 16 };
  const size = { width: 288, height: 56 };

  it("clamps dragged positions inside viewport and below WCO topbar", () => {
    expect(clampOrbPosition({ x: -100, y: 0 }, size, bounds)).toEqual({ x: 16, y: 56 });
    expect(clampOrbPosition({ x: 5000, y: 5000 }, size, bounds)).toEqual({
      x: 1280 - 288 - 16,
      y: 800 - 56 - 16,
    });
  });

  it("places default docked orb in the top-right safe corner and supports keyboard nudging", () => {
    const def = defaultDockedOrbPosition(size, bounds);
    expect(def).toEqual({ x: 976, y: 56 });

    const movedLeft = nudgeOrbPosition(def, "ArrowLeft", false, size, bounds);
    expect(movedLeft).toEqual({ x: 960, y: 56 });

    const movedDownFast = nudgeOrbPosition(def, "ArrowDown", true, size, bounds);
    expect(movedDownFast).toEqual({ x: 976, y: 96 });

    const reset = nudgeOrbPosition({ x: 200, y: 400 }, "Home", false, size, bounds);
    expect(reset).toEqual(def);
  });
});
