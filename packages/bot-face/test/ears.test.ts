// @vitest-environment node
// GOAT's horns and ears: at rest the outline people know, and in every move no dent, no spike and no corner.
import { readFileSync } from "node:fs";
import { describe, expect, it } from "vitest";
import { Face } from "../src/engine/engine.ts";
import { FACE_RIG, FACE_STATES } from "../src/engine/index.ts";
import type { FaceFrame, FaceMove, FaceState } from "../src/engine/types.ts";
import { type Contour, contours, distanceInside } from "./raster.ts";

type Point = readonly [number, number];

const FRAME = 1000 / 60;
const MOVES: readonly FaceMove[] = ["inspect", "spin", "flip", "headbutt", "hop", "nod", "shake", "flick", "wake"];

/**
 * The visible edge of the horns and ears after 6 seconds in each state, x, y, x, y, ... before the frame's transform, as the
 * engine of commit 66c4f93c04 drew it. That is the look the owner approved.
 */
const APPROVED: Record<FaceState, readonly number[]> = JSON.parse(readFileSync(new URL("./approved-ears.json", import.meta.url), "utf8"));

const make = (state: FaceState, seed: string) => new Face({ rig: "goat", seed, sizePx: 96, state });
const run = (face: Face, seconds: number, each: (time: number) => void = () => {}) => {
  for (let i = 1; i <= Math.round(seconds * 60); i++) {
    face.advance(FRAME);
    each(i / 60);
  }
};

/** A convex piece. A box around it keeps the search for what hides a point short. */
class Shape {
  readonly left: number;
  readonly right: number;
  readonly top: number;
  readonly bottom: number;
  readonly line: Contour;
  readonly part: number;
  private edges: (readonly [number, number, number, number])[] | undefined;
  constructor(line: Contour, part: number) {
    this.line = line;
    this.part = part;
    const xs = line.map((p) => p[0]);
    const ys = line.map((p) => p[1]);
    this.left = Math.min(...xs);
    this.right = Math.max(...xs);
    this.top = Math.min(...ys);
    this.bottom = Math.max(...ys);
  }
  private inside() {
    // They run clockwise on screen, so what is inside lies to the right of every edge.
    return (this.edges ??= this.line.flatMap((a, i) => {
      const b = this.line[(i + 1) % this.line.length]!;
      const length = Math.hypot(b[0] - a[0], b[1] - a[1]);
      return length < 1e-6 ? [] : [[a[0], a[1], (b[0] - a[0]) / length, (b[1] - a[1]) / length] as const];
    }));
  }
  covers(at: Point, margin: number): boolean {
    if (at[0] < this.left - margin || at[0] > this.right + margin || at[1] < this.top - margin || at[1] > this.bottom + margin) return false;
    return this.inside().every(([x, y, dx, dy]) => dx * (at[1] - y) - dy * (at[0] - x) > -margin);
  }
  /** The share of the way from a to b where it enters this piece, and where it leaves it again. */
  hides(a: Point, b: Point): readonly [number, number] | undefined {
    if (Math.max(a[0], b[0]) < this.left || Math.min(a[0], b[0]) > this.right || Math.max(a[1], b[1]) < this.top || Math.min(a[1], b[1]) > this.bottom) return undefined;
    let [from, to] = [0, 1];
    for (const [x, y, dx, dy] of this.inside()) {
      const [start, end] = [a, b].map((p) => dx * (p[1] - y) - dy * (p[0] - x) - 1e-5) as [number, number];
      if (start <= 0 && end <= 0) return undefined;
      if (start < 0) from = Math.max(from, start / (start - end));
      if (end < 0) to = Math.min(to, start / (start - end));
      if (from >= to) return undefined;
    }
    return [from, to];
  }
}

/** The pieces of the horns and ears, each with the number of its part in its layer, and the head. */
function shapes(frame: FaceFrame) {
  const plain = { ...frame, transform: [1, 0, 0, 1, 0, 0] as const };
  const [ear, , horn] = FACE_RIG.goat.parts.map((part) => part.balls.length - (part.ear ? 0 : 1)) as [number, number, number, number];
  const pieces = (["back", "front"] as const).flatMap((layer, l) => {
    const lines = contours(plain, [layer]);
    // The ears come first in a layer. An engine that draws one line for a part has too few to be told apart like this.
    const ears = [0, 1, 2].find((n) => lines.length >= n * ear && (lines.length - n * ear) % horn === 0 && lines.length - n * ear <= 2 * horn);
    return lines.map((line, i) => {
      if (ears === undefined) return new Shape(line, l * 100 + i);
      return new Shape(line, l * 100 + (i < ears * ear ? Math.floor(i / ear) : 10 + Math.floor((i - ears * ear) / horn)));
    });
  });
  return { pieces, body: new Shape(contours(plain, ["body"])[0]!, -1) };
}

type Shapes = ReturnType<typeof shapes>;

/** The top of every horn, which is meant to be sharp: the end of the first piece of its row. */
function tips(pieces: readonly Shape[]): Point[] {
  const found = new Map<number, Point>();
  for (const { line, part } of pieces) {
    if (found.has(part)) continue;
    // The point of a horn is a ball with next to no size, so all directions of it share one place.
    const at = line.find((p) => line.filter((q) => Math.hypot(p[0] - q[0], p[1] - q[1]) < 0.025).length > 8);
    if (at !== undefined) found.set(part, at);
  }
  return [...found.values()];
}

const turnBetween = (a: Point, b: Point) => (Math.atan2(a[0] * b[1] - a[1] * b[0], a[0] * b[0] + a[1] * b[1]) * 180) / Math.PI;

/** A straight stretch of the edge of a part, and the one that goes on from its end. */
interface Stretch {
  readonly a: Point;
  readonly b: Point;
  readonly long: number;
  readonly part: number;
  next: Stretch | undefined;
}

const STUB = 0.01;

/** The edge around each part: what is left of the lines of its pieces outside its other pieces. */
function outline({ pieces }: Shapes): Stretch[] {
  const all = pieces.flatMap((piece) => {
    const family = pieces.filter((other) => other !== piece && other.part === piece.part);
    return piece.line.flatMap((a, i): Stretch[] => {
      const b = piece.line[(i + 1) % piece.line.length]!;
      const long = Math.hypot(b[0] - a[0], b[1] - a[1]);
      let free: (readonly [number, number])[] = long < 1e-4 ? [] : [[0, 1]];
      for (const other of family) {
        if (free.length === 0) break;
        const hidden = other.hides(a, b);
        if (hidden === undefined) continue;
        free = free.flatMap(([from, to]) => [[from, Math.min(to, hidden[0])] as const, [Math.max(from, hidden[1]), to] as const]).filter(([from, to]) => to > from);
      }
      const at = (share: number): Point => [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share];
      // Where two pieces share a corner, rounding leaves stubs of a few thousandths that lead nowhere.
      return free.filter(([from, to]) => (from === 0 && to === 1) || (to - from) * long > STUB).map(([from, to]) => ({ a: at(from), b: at(to), long: (to - from) * long, part: piece.part, next: undefined }));
    });
  });
  for (const one of all) {
    let nearest = 0.02;
    for (const other of all) {
      const far = other === one || other.part !== one.part ? Infinity : Math.hypot(other.a[0] - one.b[0], other.a[1] - one.b[1]);
      if (far < nearest) [nearest, one.next] = [far, other];
    }
  }
  return all;
}

const turnTo = (one: Stretch, next: Stretch) => turnBetween([one.b[0] - one.a[0], one.b[1] - one.a[1]], [next.b[0] - next.a[0], next.b[1] - next.a[1]]);

/** The sharpest corner on the visible edge of a picture, outward and inward: how much the edge turns within 0.1 units. */
function corners(drawn: Shapes, line: readonly Stretch[]) {
  const { pieces, body } = drawn;
  const sharp = tips(pieces);
  let out = { angle: 0, at: [0, 0] as Point };
  let dent = { angle: 0, at: [0, 0] as Point };
  for (const one of line) {
    let angle = 0;
    let way = 0;
    for (let at = one; way <= 0.1 && at.next !== undefined; at = at.next) {
      angle += turnTo(at, at.next);
      way += at.next.long;
    }
    if (angle <= out.angle && -angle <= dent.angle) continue;
    if (sharp.some((tip) => Math.hypot(one.b[0] - tip[0], one.b[1] - tip[1]) < 0.7)) continue;
    // An edge that lies in the head or in another part, or meets it here, is no edge of its own.
    if ([body, ...pieces].some((other) => other.part !== one.part && other.covers(one.b, 0.05))) continue;
    if (angle > 0) out = { angle, at: one.b };
    else dent = { angle: -angle, at: one.b };
  }
  return { out, dent };
}

/**
 * How deep the outer side of an ear is hollow, in units: the widest gap under a line stretched over it. A hollow that is spread
 * over many small bends shows here and nowhere else. The lower side of an ear is hollow by design and is left out.
 */
function hollow({ pieces, body }: Shapes, headPitch: number): number {
  const up = -Math.cos((headPitch * Math.PI) / 180);
  let deepest = 0;
  for (const part of new Set(pieces.map((piece) => piece.part))) {
    // The horns are numbered from 10 in each layer. One line for a part has no hollow to find, so its own number does no harm.
    if (part % 100 >= 10) continue;
    const points = pieces.filter((piece) => piece.part === part).flatMap((piece) => piece.line);
    const sorted = [...points].sort((a, b) => a[0] - b[0] || a[1] - b[1]);
    const half = (from: readonly Point[]) => {
      const kept: Point[] = [];
      for (const p of from) {
        while (kept.length > 1 && turnBetween([kept.at(-1)![0] - kept.at(-2)![0], kept.at(-1)![1] - kept.at(-2)![1]], [p[0] - kept.at(-1)![0], p[1] - kept.at(-1)![1]]) <= 0) kept.pop();
        kept.push(p);
      }
      return kept.slice(0, -1);
    };
    const hull = [...half(sorted), ...half(sorted.toReversed())];
    hull.forEach((a, i) => {
      const b = hull[(i + 1) % hull.length]!;
      const length = Math.hypot(b[0] - a[0], b[1] - a[1]);
      if (length < 0.3 || (-(b[0] - a[0]) / length) * up < 0.2) return;
      for (let share = 0.05; share < 1; share += 0.05) {
        const at: Point = [a[0] + (b[0] - a[0]) * share, a[1] + (b[1] - a[1]) * share];
        // Most places lie inside a piece or close to one and cannot be the deepest.
        if ([body, ...pieces].some((shape) => shape.covers(at, deepest))) continue;
        deepest = Math.max(deepest, Math.min(...[body, ...pieces].map((shape) => -distanceInside(shape.line, at))));
      }
    });
  }
  return deepest;
}

/** Whether a place on the edge of a part lies in the head or in another part. */
const covered = ({ pieces, body }: Shapes, part: number, at: Point) => [body, ...pieces].some((other) => other.part !== part && other.covers(at, -1e-4));

/**
 * How far straight pieces of the edge cut into the curve they stand for, in units. Where two of them meet end to end, that is
 * an eighth of the shorter one times the turn between them.
 */
function facet(drawn: Shapes, line: readonly Stretch[]): { deep: number; at: Point } {
  const sharp = tips(drawn.pieces);
  let most = { deep: 0, at: [0, 0] as Point };
  for (const one of line) {
    if (one.long < 0.15) continue;
    let turn = 0;
    let way = 0;
    let last = one;
    while (last.next !== undefined && way <= 0.15) {
      turn += turnTo(last, last.next);
      last = last.next;
      if (last.long >= 0.15) break;
      way += last.long;
    }
    const deep = last === one || last.long < 0.15 ? 0 : (((turn * Math.PI) / 180) * Math.min(one.long, last.long)) / 8;
    if (deep <= most.deep || sharp.some((tip) => Math.hypot(one.b[0] - tip[0], one.b[1] - tip[1]) < 0.3)) continue;
    if ([one, last].some(({ a, b, part }) => covered(drawn, part, [(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]))) continue;
    most = { deep, at: one.b };
  }
  return most;
}

/** Points every 0.03 units or less on the visible edge of the horns and ears. */
function edge(drawn: Shapes): Point[] {
  return outline(drawn).flatMap(({ a, b, long, part }) => {
    const count = Math.ceil(long / 0.03);
    const between = Array.from({ length: count }, (_, j): Point => [a[0] + ((b[0] - a[0]) * j) / count, a[1] + ((b[1] - a[1]) * j) / count]);
    return between.filter((p) => !covered(drawn, part, p));
  });
}

describe("horns and ears", () => {
  it.each(FACE_STATES)("look as approved at rest: %s", (state) => {
    const face = make(state, "sheet");
    run(face, 6);
    const drawn = edge(shapes(face.frame()));
    const numbers = APPROVED[state];
    const approved = Array.from({ length: numbers.length / 2 }, (_, i): Point => [numbers[i * 2]!, numbers[i * 2 + 1]!]);
    const away = (from: readonly Point[], to: readonly Point[], joint: boolean) => {
      let most = { far: 0, at: [0, 0] as Point };
      for (const at of from) {
        // Where a horn stands on an ear the approved engine drew a small flare.
        if ((at[1] < 7.9 && Math.abs(Math.abs(at[0] - 12) - 3.75) < 0.75) !== joint) continue;
        const far = Math.min(...to.map((p) => Math.hypot(p[0] - at[0], p[1] - at[1])));
        if (far > most.far) most = { far, at };
      }
      return most;
    };
    for (const [name, from, to] of [["added", drawn, approved], ["missing", approved, drawn]] as const) {
      const { far, at } = away(from, to, false);
      expect(far, name + " at " + at.map((n) => n.toFixed(1)).join(",")).toBeLessThan(0.07);
      expect(away(from, to, true).far, name + " at the joint").toBeLessThan(0.2);
    }
  });

  it.each([...MOVES, ...FACE_STATES])("have no corner and no dent in any frame: %s", (start) => {
    const move = MOVES.find((name) => name === start);
    const face = make(move === undefined ? (start as FaceState) : "idle", "bot");
    if (move !== undefined) face.play(move);
    let bent = 0;
    const worst = { out: 0, dent: 0 };
    let gap = { deep: 0, time: 0 };
    let cut = { deep: 0, where: "" };
    const where = { out: "", dent: "" };
    let frames = 0;
    let seen = "";
    run(face, move === undefined ? 6 : 1.6, (time) => {
      // A state moves slowly, so a look 15 times a second is enough.
      if (move === undefined && frames++ % 4 !== 0) return;
      // A face that holds still shows the same picture again.
      const pose = JSON.stringify(face.pose());
      if (pose === seen) return;
      seen = pose;
      const drawn = shapes(face.frame());
      const line = outline(drawn);
      const found = corners(drawn, line);
      const deep = hollow(drawn, face.pose().headPitch);
      if (deep > gap.deep) gap = { deep, time };
      const flat = facet(drawn, line);
      if (flat.deep > cut.deep) cut = { deep: flat.deep, where: time.toFixed(2) + " s at " + flat.at.map((n) => n.toFixed(1)).join(",") };
      bent = Math.max(bent, Math.abs(face.pose().flapLeft), Math.abs(face.pose().flapRight));
      for (const kind of ["out", "dent"] as const) {
        if (found[kind].angle <= worst[kind]) continue;
        worst[kind] = found[kind].angle;
        where[kind] = kind + " " + time.toFixed(2) + " s at " + found[kind].at.map((n) => n.toFixed(1)).join(",");
      }
    });
    if (process.env["EARS"]) console.log("EARS", start, worst.out.toFixed(1), where.out, "|", worst.dent.toFixed(1), where.dent, "| gap", gap.deep.toFixed(3), gap.time.toFixed(2), "| cut", cut.deep.toFixed(4), cut.where);
    // A round ear end turns by 13 degrees in 0.1 units, two pixels at 400 px. A corner a person sees turns by 28.
    expect(worst.out, where.out).toBeLessThan(20);
    expect(worst.out, start).toBeGreaterThan(5);
    expect(worst.dent, where.dent).toBeLessThan(20);
    // One pixel at 1000 px is 0.02 units.
    expect(gap.deep, "hollow at " + gap.time.toFixed(2) + " s").toBeLessThan(0.03);
    // Half a pixel at 1000 px. A person sees straight pieces from about one.
    expect(cut.deep, "straight pieces at " + cut.where).toBeLessThan(0.013);
    // The ears really bend, which is what used to fold them.
    if (start === "spin" || start === "flip") expect(bent, start).toBeGreaterThan(35);
  });
});
