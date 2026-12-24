// @vitest-environment node
// GOAT's horns and ears: one line each, without a dent and without a corner, in every pose.
import { describe, expect, it } from "vitest";
import { Face } from "../src/engine/engine.ts";
import { FACE_STATES } from "../src/engine/index.ts";
import type { FaceMove, FaceState } from "../src/engine/types.ts";
import { type Contour, contours, distanceInside } from "./raster.ts";

const FRAME = 1000 / 60;
const MOVES: readonly FaceMove[] = ["inspect", "spin", "flip", "headbutt", "hop", "nod", "shake", "flick", "wake"];

const make = (state: FaceState) => new Face({ rig: "goat", seed: "bot", sizePx: 96, state });
const run = (face: Face, seconds: number, each: (time: number) => void) => {
  for (let i = 1; i <= Math.round(seconds * 60); i++) {
    face.advance(FRAME);
    each(i / 60);
  }
};

/** How many degrees a contour turns within this way from each of its points. */
function turns(contour: Contour, way: number) {
  const points = contour.filter((p, i) => {
    const before = contour[(i || contour.length) - 1]!;
    return Math.hypot(p[0] - before[0], p[1] - before[1]) > 1e-3;
  });
  const next = (i: number) => (i + 1) % points.length;
  const steps = points.map((p, i) => [points[next(i)]![0] - p[0], points[next(i)]![1] - p[1]] as const);
  const bend = points.map((_, i) => {
    const [a, b] = [steps[(i || points.length) - 1]!, steps[i]!];
    return (Math.atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]) * 180) / Math.PI;
  });
  return points.map((at, i) => {
    let angle = bend[i]!;
    let gone = Math.hypot(...steps[i]!);
    for (let j = next(i); j !== i && gone <= way; j = next(j)) {
      angle += bend[j]!;
      gone += Math.hypot(...steps[j]!);
    }
    return { angle, at };
  });
}

describe("horns and ears", () => {
  it("each keep one outline without a dent in every move and state", () => {
    for (const start of [...MOVES, ...FACE_STATES]) {
      const move = MOVES.find((name) => name === start);
      const face = make(move === undefined ? (start as FaceState) : "idle");
      if (move !== undefined) face.play(move);
      let dents = 0;
      let furthest = 0;
      run(face, move === undefined ? 6 : 1.6, () => {
        const parts = contours({ ...face.frame(), transform: [1, 0, 0, 1, 0, 0] }, ["back", "front"]);
        expect(parts, start).toHaveLength(4);
        furthest = Math.max(furthest, Math.abs(face.pose().flapLeft), Math.abs(face.pose().flapRight));
        for (const part of parts) {
          part.forEach((a, i) => {
            const b = part[(i + 1) % part.length]!;
            const c = part[(i + 2) % part.length]!;
            // Clockwise on screen, so an outline without a dent never turns the other way.
            if ((b[0] - a[0]) * (c[1] - b[1]) - (b[1] - a[1]) * (c[0] - b[0]) < -1e-4) dents++;
          });
        }
      });
      expect(dents, start).toBe(0);
      // The ears really bend, which is what used to fold them.
      if (start === "spin" || start === "flip") expect(furthest, start).toBeGreaterThan(35);
    }
  });

  it("are round in every move and state, except at the tips of the horns and where two parts meet", () => {
    for (const start of [...MOVES, ...FACE_STATES]) {
      const move = MOVES.find((name) => name === start);
      const face = make(move === undefined ? (start as FaceState) : "idle");
      if (move !== undefined) face.play(move);
      let most = 0;
      let where = "";
      run(face, move === undefined ? 6 : 1.6, (time) => {
        const frame = { ...face.frame(), transform: [1, 0, 0, 1, 0, 0] as const };
        const parts = contours(frame, ["back", "front"]);
        const body = contours(frame, ["body"])[0]!;
        for (const part of parts) {
          const bends = turns(part, 0.1);
          const sharpest = bends.reduce((a, b) => (b.angle > a.angle ? b : a));
          for (const { angle, at } of bends) {
            // Only the tip of a horn turns by more than 45 degrees in one place.
            if (angle <= most || (sharpest.angle > 45 && Math.hypot(at[0] - sharpest.at[0], at[1] - sharpest.at[1]) < 0.7)) continue;
            // What lies in the head or in another part, or meets it here, is no edge of its own.
            if ([body, ...parts].some((other) => other !== part && distanceInside(other, at) > -0.05)) continue;
            most = angle;
            where = start + " " + time.toFixed(2) + " s at " + at.map((n) => n.toFixed(1)).join(",");
          }
        }
      });
      // A round ear end turns by 13 degrees in 0.1 units, two pixels at 400 px. A corner a person sees turns by 28.
      expect(most, where).toBeLessThan(20);
      expect(most, start).toBeGreaterThan(5);
    }
  });
});
