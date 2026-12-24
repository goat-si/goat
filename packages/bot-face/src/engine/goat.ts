// Parity-Pair: crates/goat2-bot-face/src/goat.rs
// GOAT's head: a ball with solid horns and ears that pass in front of it and behind it.
import { Eyes } from "./eyes.ts";
import { clamp, item, RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import { Picture } from "./picture.ts";
import type { FaceRig, RigArt, RigGoat, RigPart } from "./rig.ts";

interface Part {
  readonly rig: RigPart;
  /** x, y, z in shares of the head radii, y up. The points of the flat outline, then the middles of the balls. */
  readonly points: Float64Array;
  /** The radius of the ball around each of them, 0 for a point of the flat outline. */
  readonly radii: Float64Array;
  readonly pivotX: number;
  readonly pivotY: number;
}

/** Two points this close to equally far in a direction count as equal and the first one wins, so rounding decides nothing. */
const TIE = 1e-9;

/** How many neighbours on each side a point of the line around a part is averaged with. */
const SOFT = 2;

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
  /** Where the points of a part are drawn. */
  private readonly drawn: Float64Array;
  /** The furthest point of a part in each direction. */
  private readonly edge: Float64Array;

  private cosYaw = 1;
  private sinYaw = 0;
  private cosPitch = 1;
  private sinPitch = 0;
  private radiusY = 1;
  private x = 0;
  private y = 0;
  private z = 0;
  private bend = 0;
  /** Depth of the nearest part. */
  private nearest = 0;

  constructor(rig: FaceRig) {
    const { goat } = rig;
    this.goat = goat;
    this.eyes = new Eyes(rig, goat);
    this.around = directions(goat.bodyPoints);
    this.edge = new Float64Array(goat.bodyPoints * 2);
    const { centre, radii } = goat;
    const across = (x: number) => (x - centre[0]) / radii[0];
    const up = (y: number) => (centre[1] - y) / radii[1];
    this.parts = goat.parts.map((part) => {
      const flat = Array.from({ length: part.points.length / 2 }, (_, i) => [item(part.points, i * 2), item(part.points, i * 2 + 1), part.z, 0] as const);
      const all = [...flat, ...part.balls];
      return {
        rig: part,
        points: Float64Array.from(all.flatMap(([x, y, z]) => [across(x), up(y), z])),
        radii: Float64Array.from(all, (point) => point[3]),
        pivotX: across(part.pivot[0]),
        pivotY: up(part.pivot[1]),
      };
    });
    this.drawn = new Float64Array(2 * Math.max(...this.parts.map((part) => part.radii.length)));
  }

  picture(): Picture {
    const { parts, bodyPoints } = this.goat;
    return new Picture(parts.length * bodyPoints, parts.length, bodyPoints, 200);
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

  /**
   * Draws one line around a part's flat outline and its balls, and notes its depth. The line is the furthest edge in
   * each direction, so it never has a dent: an ear that bends folds its flat outline, and an ear that turns shows balls
   * on both sides of it. Averaging neighbours spreads a small corner over the edges beside it and keeps a sharp tip.
   */
  private part(out: Picture, part: Part, pose: FacePose): void {
    const { goat, drawn, around, edge } = this;
    const { points, radii, rig } = part;
    this.bend = rig.ear ? (rig.side < 0 ? pose.flapLeft : pose.flapRight) * RAD * rig.side : 0;
    let depth = 0;
    for (let i = 0; i < radii.length; i++) {
      this.turn(part, points, i * 3);
      drawn[i * 2] = this.x;
      drawn[i * 2 + 1] = this.y;
      if ((radii[i] ?? NaN) > 0) depth += this.z / rig.balls.length;
    }
    const layer = depth < goat.backDepth ? out.back : out.front;
    for (let d = 0; d < around.length; d += 2) {
      const dx = around[d] ?? NaN;
      const dy = around[d + 1] ?? NaN;
      let best = 0;
      let reach = -Infinity;
      for (let i = 0; i < radii.length; i++) {
        const far = (drawn[i * 2] ?? NaN) * dx + (drawn[i * 2 + 1] ?? NaN) * dy + (radii[i] ?? NaN);
        if (far > reach + TIE) {
          reach = far;
          best = i;
        }
      }
      const radius = radii[best] ?? NaN;
      edge[d] = (drawn[best * 2] ?? NaN) + radius * dx;
      edge[d + 1] = (drawn[best * 2 + 1] ?? NaN) + radius * dy;
    }
    for (let d = 0; d < edge.length; d += 2) {
      let x = 0;
      let y = 0;
      for (let near = -SOFT; near <= SOFT; near++) {
        const i = (d + near * 2 + edge.length) % edge.length;
        x += edge[i] ?? NaN;
        y += edge[i + 1] ?? NaN;
      }
      layer.add(x / (2 * SOFT + 1), y / (2 * SOFT + 1));
    }
    layer.close();
    if (depth <= goat.nearDepth) return;
    out.near.copyLast(layer);
    this.nearest = Math.max(this.nearest, depth);
  }

  /** Bends point i of an ear, turns it with the head and puts it on screen in x, y; z is its depth. */
  private turn(part: Part, points: Float64Array, i: number): void {
    const { goat, bend } = this;
    const px = points[i] ?? NaN;
    const py = points[i + 1] ?? NaN;
    const pz = points[i + 2] ?? NaN;
    let x = px;
    let y = py;
    if (bend !== 0) {
      const outward = (px - part.pivotX) * goat.radii[0];
      const upward = (py - part.pivotY) * goat.radii[1];
      const angle = bend * clamp((part.rig.side * outward) / goat.earReach, 0, 1);
      const cos = Math.cos(angle);
      const sin = Math.sin(angle);
      x = part.pivotX + (outward * cos - upward * sin) / goat.radii[0];
      y = part.pivotY + (outward * sin + upward * cos) / goat.radii[1];
    }
    const height = y * this.cosPitch + pz * this.sinPitch;
    const depth = pz * this.cosPitch - y * this.sinPitch;
    this.x = goat.centre[0] + goat.radii[0] * (x * this.cosYaw + depth * this.sinYaw);
    this.y = goat.centre[1] - this.radiusY * height;
    this.z = depth * this.cosYaw - x * this.sinYaw;
  }
}
