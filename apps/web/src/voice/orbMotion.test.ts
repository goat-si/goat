import { describe, expect, it } from "vitest";
import { bandEnergy, followLevel, gateAboveFloor, NO_FLOOR, trackNoiseFloor, type NoiseFloor } from "./orbLevels.ts";
import { ORB_SPRING_SPEECH, orbPoseTarget, springSettled, stepSpring, type SpringState } from "./orbMotion.ts";

const run = (frames: number, frameMs: number, target: number, from: SpringState = { value: 0, velocity: 0 }) => {
  let state = from;
  for (let i = 0; i < frames; i += 1) state = stepSpring(state, target, frameMs, ORB_SPRING_SPEECH);
  return state;
};

describe("orb spring", () => {
  it("moves the same way at 30, 60 and 144 frames per second", () => {
    const at30 = run(15, 1_000 / 30, 1);
    const at60 = run(30, 1_000 / 60, 1);
    const at144 = run(72, 1_000 / 144, 1);
    expect(Math.abs(at30.value - at60.value)).toBeLessThan(0.02);
    expect(Math.abs(at144.value - at60.value)).toBeLessThan(0.02);
  });

  it("settles within 400 ms without a visible overshoot", () => {
    let state: SpringState = { value: 0, velocity: 0 };
    let peak = 0;
    for (let t = 0; t < 400; t += 16) {
      state = stepSpring(state, 1, 16, ORB_SPRING_SPEECH);
      peak = Math.max(peak, state.value);
    }
    expect(peak).toBeLessThan(1.03);
    expect(springSettled(state, 1, 0.01)).toBe(true);
  });

  it("clamps a long stall instead of jumping when frames resume", () => {
    const resumed = stepSpring({ value: 0, velocity: 0 }, 1, 5_000, ORB_SPRING_SPEECH);
    expect(resumed.value).toBeLessThan(0.6);
    expect(Number.isFinite(resumed.velocity)).toBe(true);
  });
});

describe("level follower", () => {
  it("gives the same result whether it is read once or twice per frame", () => {
    let once = 0;
    let twice = 0;
    for (let i = 0; i < 10; i += 1) {
      once = followLevel(once, 0.8, 16, 28, 160);
      twice = followLevel(twice, 0.8, 8, 28, 160);
      twice = followLevel(twice, 0.8, 8, 28, 160);
    }
    expect(Math.abs(once - twice)).toBeLessThan(1e-9);
  });

  it("rises fast and falls slower", () => {
    const up = followLevel(0, 1, 28, 28, 160);
    const down = 1 - followLevel(1, 0, 28, 28, 160);
    expect(up).toBeGreaterThan(0.6);
    expect(down).toBeLessThan(0.2);
  });
});

describe("noise floor", () => {
  const settle = (rms: number, ms: number, from: NoiseFloor = NO_FLOOR) => {
    let floor = from;
    for (let t = 0; t < ms; t += 20) floor = trackNoiseFloor(floor, rms, 20);
    return floor;
  };

  it("learns a steady fan and gates it, while speech over it still passes", () => {
    const fan = settle(0.01, 3_000);
    expect(gateAboveFloor(0.01, fan)).toBe(0);
    expect(gateAboveFloor(0.012, fan)).toBe(0);
    expect(gateAboveFloor(0.08, fan)).toBeGreaterThan(0.05);
  });

  it("rises slowly, so a held vowel does not become the background", () => {
    const quiet = settle(0.002, 1_000);
    const afterVowel = settle(0.1, 400, quiet);
    expect(afterVowel.rms!).toBeLessThan(0.002 * 1.2);
  });

  it("falls fast when the room goes quiet", () => {
    const noisy = settle(0.02, 3_000);
    const quiet = settle(0.002, 1_000, noisy);
    expect(quiet.rms!).toBeLessThan(0.003);
  });

  it("never opens the gate below -50 dBFS", () => {
    expect(gateAboveFloor(0.002, NO_FLOOR)).toBe(0);
    expect(gateAboveFloor(0.01, NO_FLOOR)).toBeGreaterThan(0);
  });
});

describe("bands", () => {
  it("separates a low voice from a bright one", () => {
    const bins = 256;
    const low = Array.from({ length: bins }, (_, i) => (i * 93.75 < 700 ? -30 : -100));
    const bright = Array.from({ length: bins }, (_, i) => (i * 93.75 > 1_800 && i * 93.75 < 4_200 ? -30 : -100));
    const a = bandEnergy(low, 48_000);
    const b = bandEnergy(bright, 48_000);
    expect(a.low).toBeGreaterThan(0.5);
    expect(a.high).toBe(0);
    expect(b.high).toBeGreaterThan(0.5);
    expect(b.low).toBe(0);
  });
});

describe("orb pose per state", () => {
  const levels = { inputLevel: 0.8, outputLevel: 0.8, inputBands: { low: 0.5, high: 0.5 }, outputBands: { low: 0.5, high: 0.5 } };
  it("the person speaking opens a halo around a still disc; GOAT speaking moves the disc", () => {
    const user = orbPoseTarget("user_speaking", levels);
    const assistant = orbPoseTarget("assistant_speaking", levels);
    expect(user.halo).toBeGreaterThan(0.5);
    expect(assistant.halo).toBe(0);
    expect(assistant.scale - 0.92).toBeGreaterThan(user.scale - 0.95);
  });
  it("a barge-in contracts the disc below every other pose", () => {
    const states = ["listening", "thinking", "working", "muted", "reconnecting", "user_speaking", "assistant_speaking"];
    const cut = orbPoseTarget("interrupted", levels).scale;
    for (const state of states) expect(orbPoseTarget(state, levels).scale).toBeGreaterThan(cut);
  });
  it("reduced motion still shows who is speaking without following the level", () => {
    const quiet = { ...levels, inputLevel: 0, outputLevel: 0 };
    expect(orbPoseTarget("user_speaking", quiet, true)).toEqual(orbPoseTarget("user_speaking", levels, true));
    expect(orbPoseTarget("user_speaking", quiet, true).halo).toBeGreaterThan(0);
  });
});
