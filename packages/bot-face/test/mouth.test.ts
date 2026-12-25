// @vitest-environment node
// A member shape's mouth: whole wherever a state looks, on a face that does not jump for it.
import { describe, expect, it } from "vitest";
import { Face } from "../src/engine/engine.ts";
import { RIM } from "../src/engine/eyes.ts";
import { FACE_RIG, FACE_STATES } from "../src/engine/index.ts";
import { MemberHead } from "../src/engine/member.ts";
import type { FacePose } from "../src/engine/motion.ts";
import type { FaceState } from "../src/engine/types.ts";
import { SHAPES } from "../src/shapes.ts";
import { type Contour, contours, distanceInside } from "./raster.ts";

type BotShape = keyof typeof SHAPES;
const NAMES = Object.keys(SHAPES) as BotShape[];
const FRAME = 1000 / 60;
/** In these the mouth may pass behind the edge. */
const BIG: readonly unknown[] = (["spin", "flip", "headbutt", "bump", "hop"] as const).map((name) => FACE_RIG.moves[name]);

/** Draws poses twice: as the engine does, and with no edge to cut a mark and no rise. */
class Twice {
  private readonly heads: readonly [MemberHead, MemberHead];
  constructor(shape: BotShape) {
    const make = () => new MemberHead(FACE_RIG, FACE_RIG.member.shapes[shape]);
    this.heads = [make(), make()];
    this.heads[1].hold = () => true;
  }
  /** The eyes and the mouth if there is one, then the body, without the frame's transform. */
  draw(pose: FacePose): readonly [Contour[], Contour[]] {
    const art = FACE_RIG.memberArt[pose.art] ?? FACE_RIG.art[pose.art];
    const [drawn, made] = this.heads.map((head, i) => {
      const out = head.picture();
      head.draw(out, art, i === 0 ? pose : { ...pose, rise: 0 });
      out.finish();
      const frame = { transform: [1, 0, 0, 1, 0, 0] as const, layers: out.layers, lift: 0 };
      return [...contours(frame, ["eyes"]), ...contours(frame, ["body"])];
    });
    return [drawn!, made!];
  }
}

const top = (line: Contour) => Math.min(...line.map(([, y]) => y));
/** How much higher a mark stands than the pose alone puts it. The top of a mouth is never at the edge below it. */
const higher = ([drawn, made]: readonly [Contour[], Contour[]], mark: number) => top(made[mark]!) - top(drawn[mark]!);
/** How far the outline of a mark, moved up, is from what is drawn. */
const off = (made: Contour, drawn: Contour, rise: number) => Math.max(...made.map(([x, y]) => Math.abs(distanceInside(drawn, [x, y - rise]))));

/** Runs a face and leaves out big moves, a short while after them, and full turns. */
function watch(face: Face, seconds: number, each: (pose: FacePose, time: number) => void) {
  const { motion } = face as unknown as { motion: { running: readonly { data: unknown }[] } };
  let wait = 0;
  for (let i = 1; i <= seconds * 60; i++) {
    face.advance(FRAME);
    wait = motion.running.some(({ data }) => BIG.includes(data)) ? 24 : wait - 1;
    if (wait <= 0) each(face.pose(), i / 60);
  }
}

describe("the mouth of a member shape", () => {
  it.each(NAMES)("stays whole wherever a state looks: %s", (rig) => {
    const twice = new Twice(rig);
    let seen = 0;
    for (const state of ["reading", "working", "waiting", "failed", "finished"] as const) {
      for (const seed of ["19", "0", "7"]) {
        let frame = 0;
        watch(new Face({ rig, seed, sizePx: 96, state }), 30, (pose, time) => {
          if (frame++ % 6 !== 0) return;
          const both = twice.draw(pose);
          const [drawn, made] = both;
          const where = state + " " + seed + " " + time.toFixed(2) + " s";
          expect(drawn.length, where).toBe(4);
          const mouth = drawn[2]!;
          const rise = higher(both, 2);
          expect(off(made[2]!, mouth, rise), where).toBeLessThan(0.06);
          expect(Math.min(...mouth.map((point) => distanceInside(drawn[3]!, point))), where).toBeGreaterThan(RIM - 0.06);
          // Where the face stands higher the eyes went with it, and no notch above cuts them.
          if (FACE_RIG.member.shapes[rig].rise?.[state] !== undefined) {
            for (const eye of [0, 1]) expect(off(made[eye]!, drawn[eye]!, rise), where).toBeLessThan(0.06);
          }
          seen++;
        });
      }
    }
    expect(seen).toBeGreaterThan(1000);
  });

  it.each(NAMES)("never makes the face jump: %s", (rig) => {
    const twice = new Twice(rig);
    for (const state of ["reading", "working"] as const) {
      for (const [seed, sizePx] of [["19", 56], ["7", 56], ["0", 36], ["a", 96]] as const) {
        const face = new Face({ rig, seed, sizePx, state });
        let before: number | null = higher(twice.draw(face.pose()), 2);
        for (let i = 1; i <= 30 * 60; i++) {
          face.advance(FRAME);
          const pose = face.pose();
          // In a turn the mouth goes behind the edge.
          const shown = Math.cos((pose.gazeYaw * Math.PI) / 180) * Math.cos((pose.gazePitch * Math.PI) / 180) > 0.75;
          const both = shown ? twice.draw(pose) : null;
          const now = both !== null && both[0].length === 4 ? higher(both, 2) : null;
          // From the first frame on the face moves as its pose does and in no other way.
          if (now !== null && before !== null && Math.abs(now - before) > 0.001) {
            expect.fail([state, seed, sizePx, "px", (i / 60).toFixed(2), "s:", (now - before).toFixed(3), "units in a frame"].join(" "));
          }
          before = now;
        }
      }
    }
  });

  it("stands as high still as in its first live frame, and the still eyes are whole", () => {
    for (const rig of NAMES) {
      const twice = new Twice(rig);
      for (const state of FACE_STATES) {
        const where = rig + " " + state;
        const rise = FACE_RIG.member.shapes[rig].rise?.[state] ?? 0;
        const live = new Face({ rig, seed: "7", sizePx: 56, state });
        const small = new Face({ rig, seed: "7", sizePx: 16, state });
        expect(live.pose().rise, where).toBe(rise);
        expect(small.pose().rise, where).toBe(rise);
        const still = contours(live.rest(), ["body", "eyes"]);
        expect(contours(live.frame(), ["body", "eyes"]), where).toEqual(still);
        expect(contours(small.frame(), ["body", "eyes"]), where).toEqual(still);
        const [drawn, made] = twice.draw(small.pose());
        for (let mark = 0; mark < drawn.length - 1; mark++) expect(off(made[mark]!, drawn[mark]!, rise), where).toBeLessThan(0.001);
      }
    }
  });

  it("keeps its height when a face starts, and between a still size and a moving one", () => {
    for (const state of ["reading", "working", "failed"] as const) {
      const rise = FACE_RIG.member.shapes.clover.rise![state]!;
      const face = new Face({ rig: "clover", seed: "19", sizePx: 56, state });
      const hold = (px: number) => {
        face.setSize(px);
        for (let i = 0; i <= 60; i++) {
          expect(face.pose().rise, state + " " + px + " px, frame " + i).toBeCloseTo(rise, 9);
          face.advance(FRAME);
        }
      };
      for (const px of [56, 16, 56, 24, 16, 96]) hold(px);
      // A still face that changes its state takes the new height at once, like its eyes, and starts from there.
      face.setSize(16);
      face.setState("idle");
      expect(face.pose().rise).toBe(0);
      face.setState(state);
      hold(56);
    }
  });

  it("eases from one state to the next", () => {
    const twice = new Twice("clover");
    const face = new Face({ rig: "clover", seed: "19", sizePx: 56, state: "idle" });
    const order: readonly FaceState[] = ["reading", "working", "idle", "failed", "reading", "waiting", "working", "sleeping", "reading", "finished"];
    let before = 0;
    let checked = 0;
    for (const state of order) {
      face.setState(state);
      let last = 0;
      watch(face, 3, (pose, time) => {
        const now = higher(twice.draw(pose), 0);
        // A hop in between is left out.
        if (time - last < 0.02) {
          expect(Math.abs(now - before), state + " " + time.toFixed(2) + " s").toBeLessThan(0.12);
          checked++;
        }
        before = now;
        last = time;
      });
    }
    expect(checked).toBeGreaterThan(1000);
  });
});
