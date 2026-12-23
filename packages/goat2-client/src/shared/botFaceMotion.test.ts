import { describe, expect, it } from "vitest";

import {
  FACE_MOTION_RANK,
  createFaceMotionArbiter,
  faceMotionEligible,
  faceMotionStatePriority,
} from "./botFaceMotion.ts";

describe("faceMotionStatePriority", () => {
  it("ranks active work above waiting, waiting above idle, and an old failure last", () => {
    expect(faceMotionStatePriority("working")).toBeGreaterThan(faceMotionStatePriority("waiting"));
    expect(faceMotionStatePriority("waiting")).toBeGreaterThan(faceMotionStatePriority("idle"));
    expect(faceMotionStatePriority("idle")).toBeGreaterThan(faceMotionStatePriority("failed"));
    expect(faceMotionStatePriority("connecting")).toBe(0);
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

  it("lets a failed face play its head shake, and never moves the still connecting face", () => {
    expect(faceMotionEligible({ state: "failed", ...visible })).toBe(true);
    expect(faceMotionEligible({ state: "connecting", ...visible })).toBe(false);
  });

  it("ranks a run that has just failed with what needs attention, and an old failure below everything", () => {
    expect(faceMotionStatePriority("failed", true)).toBe(faceMotionStatePriority("waiting"));
    expect(faceMotionStatePriority("failed")).toBeLessThan(faceMotionStatePriority("sleeping"));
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

  it("gives a touched face the motion over any claim, the last one touched first, and gives it back", () => {
    const arbiter = createFaceMotionArbiter();
    arbiter.claim(1, FACE_MOTION_RANK.header, 5_000);
    arbiter.touch(2);
    expect(arbiter.owner()).toBe(2);
    arbiter.touch(3);
    expect(arbiter.owner()).toBe(3);
    arbiter.claim(1, FACE_MOTION_RANK.header, 9_000);
    expect(arbiter.owner()).toBe(3);
    arbiter.releaseTouch(3);
    expect(arbiter.owner()).toBe(2);
    arbiter.releaseTouch(2);
    expect(arbiter.owner()).toBe(1);
  });

  it("does not take a repeated claim for a newer one", () => {
    const arbiter = createFaceMotionArbiter();
    arbiter.claim(1, FACE_MOTION_RANK.list, null);
    arbiter.claim(2, FACE_MOTION_RANK.list, null);
    arbiter.claim(1, FACE_MOTION_RANK.list, null);
    expect(arbiter.owner()).toBe(2);
  });
});
