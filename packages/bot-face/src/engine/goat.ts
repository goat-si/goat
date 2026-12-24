// Parity-Pair: crates/goat2-bot-face/src/goat.rs
// GOAT's head: a ball with solid horns and ears that pass in front of it and behind it.
import { Eyes } from "./eyes.ts";
import { clamp, item, RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import { Picture } from "./picture.ts";
import type { FaceRig, RigArt, RigGoat, RigPart } from "./rig.ts";

interface Part {
  readonly rig: RigPart;
  /** The middles of the balls, x, y, z in shares of the head radii, y up. */
  readonly points: Float64Array;
  readonly pivotX: number;
  readonly pivotY: number;
}

/** Two points this close to equally far in a direction count as equal and the first one wins, so rounding decides nothing. */
const TIE = 1e-9;

/** Cosine and sine of count equal angles from 0. */
export function directions(count: number): Float64Array {
  const out = new Float64Array(count * 2);
  for (let i = 0; i < count; i++) {
    const angle = (2 * Math.PI * i) / count;
    out[i * 2] = Math.cos(angle);
    out[i * 2 + 1] = Math.sin(angle);
  }
  return out;
}

export class GoatHead {
  private readonly goat: RigGoat;
  private readonly eyes: Eyes;
  private readonly parts: readonly Part[];
  private readonly around: Float64Array;
  /** Drawn x, y and radius of the balls of a part. */
  private readonly drawn: Float64Array;
  /** The edge of a ball of radius 1 as the head is turned: x and y of its furthest point in a direction, and how far that is. */
  private readonly edge: Float64Array;
  /** 1 for each direction in which the second ball of a piece reaches further, and the same for the piece after it. */
  private readonly ahead: Uint8Array;
  private readonly after: Uint8Array;

  private cosYaw = 1;
  private sinYaw = 0;
  private cosPitch = 1;
  private sinPitch = 0;
  private radiusY = 1;
  private x = 0;
  private y = 0;
  private z = 0;
  private bend = 0;
  /** The point of an ear that was bent last, and by how much. */
  private bentX = 0;
  private bentY = 0;
  private bentBy = 0;
  /** Depth of the nearest part. */
  private nearest = 0;

  constructor(rig: FaceRig) {
    const { goat } = rig;
    this.goat = goat;
    this.eyes = new Eyes(rig, goat);
    this.around = directions(goat.bodyPoints);
    this.edge = new Float64Array(goat.bodyPoints * 3);
    this.ahead = new Uint8Array(goat.bodyPoints);
    this.after = new Uint8Array(goat.bodyPoints);
    const { centre, radii } = goat;
    const across = (x: number) => (x - centre[0]) / radii[0];
    const up = (y: number) => (centre[1] - y) / radii[1];
    this.parts = goat.parts.map((part) => ({
      rig: part,
      points: Float64Array.from(part.balls.flatMap(([x, y, z]) => [across(x), up(y), z])),
      pivotX: across(part.pivot[0]),
      pivotY: up(part.pivot[1]),
    }));
    this.drawn = new Float64Array(3 * (1 + Math.max(...goat.parts.map((part) => part.balls.length))));
  }

  picture(): Picture {
    const { parts, bodyPoints } = this.goat;
    const pieces = parts.reduce((sum, part) => sum + part.balls.length - (part.ear ? 0 : 1), 0);
    return new Picture(pieces * bodyPoints, pieces, bodyPoints, 200);
  }

  draw(out: Picture, art: RigArt, pose: FacePose): void {
    const { goat } = this;
    const cx = goat.centre[0];
    const cy = goat.centre[1];
    const rx = goat.radii[0];
    const ry = goat.radii[1];
    this.cosYaw = Math.cos(pose.headYaw * RAD);
    this.sinYaw = Math.sin(pose.headYaw * RAD);
    this.cosPitch = Math.cos(pose.headPitch * RAD);
    this.sinPitch = Math.sin(pose.headPitch * RAD);
    // The head is deeper than it is high by the difference of its radii, so a nod changes its height.
    const high = ry * this.cosPitch;
    const deep = rx * this.sinPitch;
    this.radiusY = Math.sqrt(high * high + deep * deep);

    this.turnBalls();
    this.nearest = 0;
    for (const part of this.parts) this.part(out, part, pose);
    out.near.opacity = clamp((this.nearest - goat.nearDepth) * goat.nearGain, 0, goat.nearMax);

    const { around } = this;
    for (let i = 0; i < around.length; i += 2) {
      out.body.add(cx + rx * (around[i] ?? NaN), cy + this.radiusY * (around[i + 1] ?? NaN));
    }
    out.body.close();
    this.eyes.atX = cx;
    this.eyes.atY = cy;
    this.eyes.radiusY = this.radiusY;
    this.eyes.draw(out.eyes, art, pose, null);
  }

  /** The balls are flat from front to back, so they get narrower as the head turns, but never as thin as a sheet. */
  private turnBalls(): void {
    const { around, edge, goat } = this;
    const flat = 1 - goat.thickness * goat.thickness;
    // The way from back to front, on screen.
    const zx = this.cosPitch * this.sinYaw;
    const zy = -this.sinPitch;
    for (let i = 0, d = 0; i < edge.length; i += 3, d += 2) {
      const dx = around[d] ?? NaN;
      const dy = around[d + 1] ?? NaN;
      const along = dx * zx + dy * zy;
      const far = Math.sqrt(1 - flat * along * along);
      edge[i] = (dx - flat * along * zx) / far;
      edge[i + 1] = (dy - flat * along * zy) / far;
      edge[i + 2] = far;
    }
  }

  /**
   * Draws a part as one piece for every two neighbours in its row of balls, the shape a band around the two would have, and
   * notes its depth. One fill joins the pieces. A part keeps the hollow sides of its outline this way, however it is bent or turned.
   */
  private part(out: Picture, part: Part, pose: FacePose): void {
    const { goat, drawn, edge } = this;
    let { ahead, after } = this;
    const count = ahead.length;
    const { points, rig } = part;
    const { balls } = rig;
    this.bend = rig.ear ? (rig.side < 0 ? pose.flapLeft : pose.flapRight) * RAD * rig.side : 0;
    let depth = 0;
    let weight = 0;
    for (let i = 0; i < balls.length; i++) {
      const [, , , radius, free] = item(balls, i);
      this.turn(part, points, i * 3, free);
      drawn[i * 3] = this.x;
      drawn[i * 3 + 1] = this.y;
      drawn[i * 3 + 2] = radius;
      const share = radius * radius * free;
      depth += this.z * share;
      weight += share;
    }
    depth /= weight;
    const layer = depth < goat.backDepth ? out.back : out.front;
    const near = depth > goat.nearDepth;
    if (near) this.nearest = Math.max(this.nearest, depth);
    // One more piece from the root of an ear fills the hollow below it. It reaches further out as the ear hangs down, or the
    // inner side of the bend would be a crease.
    const last = balls.length - (rig.ear ? 0 : 1);
    const [short, long] = goat.fill;
    const share = clamp((-this.bend * rig.side - goat.fillFrom) / goat.fillOver, 0, 1);
    for (let k = 0; k < 3; k++) {
      const start = drawn[short * 3 + k] ?? NaN;
      if (rig.ear) drawn[last * 3 + k] = start + ((drawn[long * 3 + k] ?? NaN) - start) * share;
    }
    let further = this.reach(ahead, 0, 1);
    for (let b = 1; b <= last; b++) {
      const from = b < balls.length ? b - 1 : 0;
      if (from === 0 && b > 1) further = this.reach(ahead, 0, b);
      const onward = b < balls.length - 1 ? this.reach(after, b, b + 1) : 0;
      // The piece before covers the round back of this one and the piece after it the round front, so only the sides are
      // drawn. A piece that lies inside one of the two adds nothing, and three points stand for it. The first piece and the
      // ends of a row are drawn whole.
      const inside = b > 1 && (further === 0 || (further === count && onward === count));
      const front = onward > 0 && onward < count;
      for (let d = 0; d < count; d++) {
        const next = ahead[d] === 1;
        const left = (d || count) - 1;
        const right = (d + 1) % count;
        const side = ahead[left] !== ahead[d] || ahead[right] !== ahead[d];
        const covered = next ? front && after[left] === 1 && after[d] === 1 && after[right] === 1 : b > 1;
        const hidden = inside ? (d * 3) % count > 0 : covered && !side;
        if (hidden) continue;
        const ball = (next ? b : from) * 3;
        const size = drawn[ball + 2] ?? NaN;
        layer.add((drawn[ball] ?? NaN) + size * (edge[d * 3] ?? NaN), (drawn[ball + 1] ?? NaN) + size * (edge[d * 3 + 1] ?? NaN));
      }
      layer.close();
      if (near) out.near.copyLast(layer);
      [ahead, after] = [after, ahead];
      further = onward;
    }
  }

  /** Notes the directions in which a ball reaches further than another, and counts them. */
  private reach(further: Uint8Array, ball: number, next: number): number {
    const { drawn, around, edge } = this;
    const x = (drawn[next * 3] ?? NaN) - (drawn[ball * 3] ?? NaN);
    const y = (drawn[next * 3 + 1] ?? NaN) - (drawn[ball * 3 + 1] ?? NaN);
    const radius = (drawn[next * 3 + 2] ?? NaN) - (drawn[ball * 3 + 2] ?? NaN);
    let count = 0;
    for (let d = 0; d < further.length; d++) {
      count += further[d] = x * (around[d * 2] ?? NaN) + y * (around[d * 2 + 1] ?? NaN) + radius * (edge[d * 3 + 2] ?? NaN) > TIE ? 1 : 0;
    }
    return count;
  }

  /**
   * Bends point i of an ear, down by its own share and up evenly, turns it with the head and puts it on screen in x, y; z is its
   * depth. The row bends like a spine, each step from the point before it, so the outer side stays a round curve.
   */
  private turn(part: Part, points: Float64Array, i: number, free: number): void {
    const { goat, bend } = this;
    let x = points[i] ?? NaN;
    let y = points[i + 1] ?? NaN;
    const pz = points[i + 2] ?? NaN;
    if (bend !== 0) {
      const { side } = part.rig;
      const angle = bend * (bend * side < 0 ? free : clamp((side * (x - part.pivotX) * goat.radii[0]) / goat.earReach, 0, 1));
      if (i > 0) {
        const across = (x - (points[i - 3] ?? NaN)) * goat.radii[0];
        const up = (y - (points[i - 2] ?? NaN)) * goat.radii[1];
        const cos = Math.cos((angle + this.bentBy) / 2);
        const sin = Math.sin((angle + this.bentBy) / 2);
        x = this.bentX + (across * cos - up * sin) / goat.radii[0];
        y = this.bentY + (across * sin + up * cos) / goat.radii[1];
      }
      this.bentBy = angle;
      this.bentX = x;
      this.bentY = y;
    }
    const height = y * this.cosPitch + pz * this.sinPitch;
    const depth = pz * this.cosPitch - y * this.sinPitch;
    this.x = goat.centre[0] + goat.radii[0] * (x * this.cosYaw + depth * this.sinYaw);
    this.y = goat.centre[1] - this.radiusY * height;
    this.z = depth * this.cosYaw - x * this.sinYaw;
  }
}
