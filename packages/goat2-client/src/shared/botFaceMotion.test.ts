import { describe, expect, it } from "vitest";

import type { GoatBotFaceState } from "./botFaceHead.ts";
import {
  FACE_MOTION_RANK,
  GOAT_EYE_HALF_SEP,
  SPHERE_EYE_BASE_LON_DEG,
  botFacePhaseDelayMs,
  createFaceMotionArbiter,
  faceMotionEligible,
  faceMotionStatePriority,
  goatBotFaceMotion,
  projectSphericalEyes,
  type FaceMotion,
} from "./botFaceMotion.ts";

function faceMotionStillFraction(motion: FaceMotion): number {
  let still = 0;
  for (let index = 1; index < motion.frames.length; index++) {
    const previous = motion.frames[index - 1];
    const frame = motion.frames[index];
    if (previous === undefined || frame === undefined) continue;
    if (
      previous.x === frame.x &&
      (previous.y ?? 0) === (frame.y ?? 0) &&
      previous.scaleY === frame.scaleY &&
      (previous.yawDeg ?? 0) === (frame.yawDeg ?? 0)
    ) {
      still += frame.at - previous.at;
    }
  }
  return still;
}

const ALL: ReadonlyArray<GoatBotFaceState> = [
  "idle",
  "reading",
  "working",
  "waiting",
  "failed",
  "finished",
  "sleeping",
];

describe("goatBotFaceMotion", () => {
  it("provides lively choreographies for active and ambient states while holding failed still", () => {
    expect(ALL.filter((state) => goatBotFaceMotion(state) !== null)).toEqual([
      "idle",
      "reading",
      "working",
      "waiting",
      "finished",
      "sleeping",
    ]);
    expect(goatBotFaceMotion("failed")).toBeNull();
  });

  it("holds still for at least half of every cycle", () => {
    for (const state of ALL) {
      const motion = goatBotFaceMotion(state);
      if (motion !== null) expect(faceMotionStillFraction(motion), state).toBeGreaterThanOrEqual(0.5);
    }
  });

  it("varies idle and working motion deterministically by seed and spreads phase delays", () => {
    const seeds = ["bot-a", "bot-b", "bot-c", "bot-d", "bot-e", "bot-f"];
    const idleCycles = new Set(seeds.map((s) => goatBotFaceMotion("idle", s)?.cycleMs));
    expect(idleCycles.size).toBeGreaterThan(1);
    const delays = new Set(seeds.map((s) => botFacePhaseDelayMs(s, 6800)));
    expect(delays.size).toBeGreaterThan(1);
    expect(botFacePhaseDelayMs("bot-a", 6800)).toBe(botFacePhaseDelayMs("bot-a", 6800));
  });

  it("ranks active work states above ambient idle and sleeping states and keeps connecting still", () => {
    expect(faceMotionStatePriority("working")).toBeGreaterThan(faceMotionStatePriority("waiting"));
    expect(faceMotionStatePriority("waiting")).toBeGreaterThan(faceMotionStatePriority("idle"));
    expect(faceMotionStatePriority("idle")).toBeGreaterThan(faceMotionStatePriority("failed"));
    expect(faceMotionStatePriority("connecting")).toBe(0);
    expect(goatBotFaceMotion("connecting")).toBeNull();
    // Default shared finished remains loop-safe (2200ms) for mobile NativeAnimated.loop;
    // Web opts into the 620ms one-shot 280ms settle via { oneShot: true }.
    expect(goatBotFaceMotion("finished")?.cycleMs).toBe(2_200);
    expect(goatBotFaceMotion("finished")?.iterations).toBeUndefined();
    const webFinished = goatBotFaceMotion("finished", null, { oneShot: true });
    expect(webFinished?.cycleMs).toBe(620);
    expect(webFinished?.iterations).toBe(1);
    expect(faceMotionStillFraction(webFinished!)).toBeGreaterThanOrEqual(0.5);
    // Keep shared frame.x bounded <= 0.85 for mobile whole-pair translation while web uses yawDeg.
    for (const state of ALL) {
      const motion = goatBotFaceMotion(state);
      if (!motion) continue;
      for (const frame of motion.frames) {
        expect(Math.abs(frame.x), state).toBeLessThanOrEqual(0.85);
      }
    }
  });

  it("holds still for at least half of every seeded idle/working variant including yaw", () => {
    for (const seed of ["bot-a", "bot-b", "bot-c", "bot-d", "bot-e", "bot-f"]) {
      for (const state of ["idle", "working"] as const) {
        const motion = goatBotFaceMotion(state, seed);
        expect(motion).not.toBeNull();
        expect(faceMotionStillFraction(motion!), `${state}:${seed}`).toBeGreaterThanOrEqual(0.5);
      }
    }
  });

  it("projects spherical eye convergence and foreshortening accurately at 24° and 26°", () => {
    expect(SPHERE_EYE_BASE_LON_DEG).toBe(26);
    expect(GOAT_EYE_HALF_SEP).toBe(3.1);
    expect(GOAT_EYE_HALF_SEP / Math.sin((SPHERE_EYE_BASE_LON_DEG * Math.PI) / 180)).toBeCloseTo(
      7.0715,
      3,
    );

    const p24 = projectSphericalEyes(24);
    expect(p24.left.scaleX).toBeCloseTo(1.112, 3);
    expect(p24.right.scaleX).toBeCloseTo(0.715, 3);
    expect(p24.left.dx).toBeCloseTo(2.853, 2);
    expect(p24.right.dx).toBeCloseTo(2.317, 2);
    // Near eye advances farther than far eye -> smooth spherical convergence
    expect(p24.left.dx).toBeGreaterThan(p24.right.dx);

    const p26 = projectSphericalEyes(26);
    expect(p26.left.scaleX).toBeCloseTo(1.113, 3);
    expect(p26.right.scaleX).toBeCloseTo(0.685, 3);
  });
});

describe("faceMotionEligible", () => {
  const visible = { visible: true, active: true, reducedMotion: false } as const;

  it("lets a working face move while it is seen", () => {
    expect(faceMotionEligible({ state: "working", ...visible })).toBe(true);
  });

  it("keeps the face still under reduce motion, off screen or in the background", () => {
    expect(faceMotionEligible({ state: "working", ...visible, reducedMotion: true })).toBe(false);
    expect(faceMotionEligible({ state: "working", ...visible, visible: false })).toBe(false);
    expect(faceMotionEligible({ state: "reading", ...visible, active: false })).toBe(false);
  });

  it("never moves a still state", () => {
    expect(faceMotionEligible({ state: "failed", ...visible })).toBe(false);
  });
});

describe("createFaceMotionArbiter", () => {
  it("gives the motion to the chat header over the list and the rail", () => {
    const arbiter = createFaceMotionArbiter();
    arbiter.claim(1, FACE_MOTION_RANK.rail, 0);
    arbiter.claim(2, FACE_MOTION_RANK.header, 0);
    arbiter.claim(3, FACE_MOTION_RANK.list, 0);
    expect(arbiter.owner()).toBe(2);
  });

  it("moves the list face whose work started most recently", () => {
    const arbiter = createFaceMotionArbiter();
    arbiter.claim(1, FACE_MOTION_RANK.list, 2_000);
    arbiter.claim(2, FACE_MOTION_RANK.list, 1_000);
    expect(arbiter.owner()).toBe(1);
  });

  it("ranks a face without a start time below a timed one, then by newest claim", () => {
    const arbiter = createFaceMotionArbiter();
    arbiter.claim(1, FACE_MOTION_RANK.list, 1_000);
    arbiter.claim(2, FACE_MOTION_RANK.list, null);
    expect(arbiter.owner()).toBe(1);
    arbiter.release(1);
    arbiter.claim(3, FACE_MOTION_RANK.list, null);
    expect(arbiter.owner()).toBe(3);
  });

  it("hands the motion on when the owner stops and tells listeners once", () => {
    const arbiter = createFaceMotionArbiter();
    const changes: Array<number | null> = [];
    arbiter.subscribe(() => changes.push(arbiter.owner()));
    arbiter.claim(1, FACE_MOTION_RANK.header, 0);
    arbiter.claim(2, FACE_MOTION_RANK.list, 0);
    arbiter.release(1);
    arbiter.release(2);
    expect(changes).toEqual([1, 2, null]);
  });
});
