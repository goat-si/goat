import { describe, expect, it } from "vitest";
import {
  ASSISTANT_SPEAKING_RMS_THRESHOLD,
  canStopLiveVoiceSpeaking,
  deriveLiveVoiceOrbState,
  formatLiveVoiceElapsed,
  INTERRUPTED_VISIBLE_MS,
  LiveVoiceHeldWorkQueue,
  resolveLiveVoiceKey,
  USER_SPEAKING_RMS_THRESHOLD,
} from "./liveVoiceStateMachine.ts";
import {
  clampOrbPosition,
  defaultDockedOrbPosition,
  nudgeOrbPosition,
} from "./orbPosition.ts";

describe("deriveLiveVoiceOrbState", () => {
  const base = { sessionState: "listening", muted: false, vadActive: false, inputLevel: 0, outputLevel: 0 } as const;

  it("shows nothing for an idle call and for a closed call that is not kept on screen", () => {
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "idle" })).toBeNull();
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "closed" })).toBeNull();
    expect(deriveLiveVoiceOrbState({ ...base, sessionState: "closed", ended: true })).toBe("ended");
  });

  it("follows the precedence error, connecting, reconnecting, switching, muted, hearing, interrupted, speaking, working, thinking, listening", () => {
    const everything = {
      ...base,
      sessionState: "speaking",
      muted: true,
      vadActive: true,
      inputLevel: 0.9,
      outputLevel: 0.9,
      runningActivityCount: 2,
      interruptedAtMs: 1_000,
      nowMs: 1_500,
      reconnecting: true,
      switching: true,
    } as const;
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "error" })).toBe("error");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "error", setupNeeded: true })).toBe("setup_needed");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting" })).toBe("reconnecting");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting", reconnecting: false })).toBe("switching");
    expect(deriveLiveVoiceOrbState({ ...everything, sessionState: "connecting", reconnecting: false, switching: false })).toBe("connecting");
    const running = { ...everything, reconnecting: false, switching: false } as const;
    expect(deriveLiveVoiceOrbState(running)).toBe("muted");
    expect(deriveLiveVoiceOrbState({ ...running, muted: false })).toBe("user_speaking");
    expect(deriveLiveVoiceOrbState({ ...running, muted: false, vadActive: false, inputLevel: USER_SPEAKING_RMS_THRESHOLD })).toBe("user_speaking");
    const quiet = { ...running, muted: false, vadActive: false, inputLevel: 0.01 } as const;
    expect(deriveLiveVoiceOrbState(quiet)).toBe("interrupted");
    // Interrupted shows for 1.2 s, then the call is simply what it is doing.
    expect(deriveLiveVoiceOrbState({ ...quiet, nowMs: 1_000 + INTERRUPTED_VISIBLE_MS })).toBe("assistant_speaking");
    expect(deriveLiveVoiceOrbState({ ...quiet, interruptedAtMs: null, sessionState: "listening", outputLevel: ASSISTANT_SPEAKING_RMS_THRESHOLD })).toBe("assistant_speaking");
    const silent = { ...quiet, interruptedAtMs: null, outputLevel: 0 } as const;
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "thinking" })).toBe("working");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "thinking", runningActivityCount: 0 })).toBe("thinking");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "listening", runningActivityCount: 0 })).toBe("listening");
    expect(deriveLiveVoiceOrbState({ ...silent, sessionState: "interrupted", runningActivityCount: 0 })).toBe("listening");
  });

  it("takes hearing, speaking, interrupted and thinking from the v2 host's phase, not from audio levels", () => {
    const v2 = (input: "listening" | "speech" | "muted", output: "idle" | "thinking" | "playing" | "cut", runningActivityCount = 0) =>
      deriveLiveVoiceOrbState({ ...base, inputLevel: 0.9, outputLevel: 0.9, runningActivityCount, phase: { input, output } });
    expect(v2("speech", "playing")).toBe("user_speaking");
    expect(v2("muted", "playing")).toBe("muted");
    expect(v2("listening", "playing")).toBe("assistant_speaking");
    expect(v2("listening", "cut")).toBe("interrupted");
    expect(v2("listening", "thinking")).toBe("thinking");
    expect(v2("listening", "thinking", 1)).toBe("working");
    expect(v2("listening", "idle")).toBe("listening");
  });

  it("offers Stop speaking only while there is something to stop", () => {
    expect((["assistant_speaking", "thinking", "working"] as const).every((state) => canStopLiveVoiceSpeaking(state))).toBe(true);
    expect((["listening", "user_speaking", "muted", "connecting", "ended", "error", null] as const).some((state) => canStopLiveVoiceSpeaking(state))).toBe(false);
  });

  it("maps keys to call actions: Escape never ends a call, Alt shortcuts yield to text fields", () => {
    const key = (init: Partial<{ key: string; code: string; altKey: boolean; metaKey: boolean; ctrlKey: boolean; shiftKey: boolean }>) => ({
      key: "",
      code: "",
      altKey: false,
      metaKey: false,
      ctrlKey: false,
      shiftKey: false,
      ...init,
    });
    const call = { active: true, terminalView: false, expanded: true, typing: false, canType: true };
    const free = { inTextField: false, escapeOwned: false };
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), call, free)).toBe("collapse");
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, typing: true }, free)).toBe("exit_typing");
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, expanded: false }, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), call, { ...free, escapeOwned: true })).toBeNull();
    expect(resolveLiveVoiceKey(key({ key: "Escape" }), { ...call, active: false, terminalView: true }, free)).toBe("close");
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), call, free)).toBe("mute");
    expect(resolveLiveVoiceKey(key({ code: "Period", altKey: true }), call, free)).toBe("stop_speaking");
    expect(resolveLiveVoiceKey(key({ code: "KeyT", altKey: true }), call, free)).toBe("type");
    expect(resolveLiveVoiceKey(key({ code: "KeyT", altKey: true }), { ...call, canType: false }, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), call, { ...free, inTextField: true })).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true, shiftKey: true }), call, free)).toBeNull();
    expect(resolveLiveVoiceKey(key({ code: "KeyM", altKey: true }), { ...call, active: false }, free)).toBeNull();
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
