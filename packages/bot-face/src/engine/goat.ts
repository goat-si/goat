// Parity-Pair: crates/goat2-bot-face/src/goat.rs
// GOAT's head: a ball with solid horns and ears that pass in front of it and behind it.
import { Eyes } from "./eyes.ts";
import { clamp, item, RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import { Picture } from "./picture.ts";
import type { FaceRig, RigArt, RigGoat, RigPart } from "./rig.ts";

interface Part {
  readonly rig: RigPart;
  /** x, y, z in shares of the head radii, y up. */
  readonly flat: Float64Array;
  readonly balls: Float64Array;
  readonly radii: Float64Array;
  readonly pivotX: number;
  readonly pivotY: number;
}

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
  private readonly bodyAround: Float64Array;
  /** Drawn x, y and radius of a part's balls. */
  private readonly drawn: Float64Array;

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
    this.around = directions(goat.ballPoints);
    this.bodyAround = directions(goat.bodyPoints);
    this.parts = goat.parts.map((part) => ({
      rig: part,
      flat: this.shares(part.points.length / 2, (i) => [(part.points[i * 2] ?? NaN), (part.points[i * 2 + 1] ?? NaN), part.z]),
      balls: this.shares(part.balls.length, (i) => item(part.balls, i)),
      radii: Float64Array.from(part.balls, (ball) => ball[3]),
      pivotX: (part.pivot[0] - goat.centre[0]) / goat.radii[0],
      pivotY: (goat.centre[1] - part.pivot[1]) / goat.radii[1],
    }));
    this.drawn = new Float64Array(3 * Math.max(...goat.parts.map((part) => part.balls.length)));
  }

  picture(): Picture {
    const { parts, ballPoints, bodyPoints } = this.goat;
    const partPoints = parts.reduce((sum, part) => sum + ballPoints + part.points.length / 2, 0);
    return new Picture(partPoints, parts.length * 2, bodyPoints, 200);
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

    const { bodyAround } = this;
    for (let i = 0; i < bodyAround.length; i += 2) {
      out.body.add(cx + rx * (bodyAround[i] ?? NaN), cy + this.radiusY * (bodyAround[i + 1] ?? NaN));
    }
    out.body.close();
    this.eyes.atX = cx;
    this.eyes.atY = cy;
    this.eyes.radiusY = this.radiusY;
    this.eyes.draw(out.eyes, art, pose, null);
  }

  /** Draws the outline of a part's balls and its flat outline, and notes its depth. */
  private part(out: Picture, part: Part, pose: FacePose): void {
    const { goat, drawn, around } = this;
    const { balls, flat, rig } = part;
    this.bend = rig.ear ? (rig.side < 0 ? pose.flapLeft : pose.flapRight) * RAD * rig.side : 0;
    let depth = 0;
    for (let i = 0; i < rig.balls.length; i++) {
      this.turn(part, balls, i * 3);
      drawn[i * 3] = this.x;
      drawn[i * 3 + 1] = this.y;
      drawn[i * 3 + 2] = part.radii[i] ?? NaN;
      depth += this.z / rig.balls.length;
    }
    const layer = depth < goat.backDepth ? out.back : out.front;
    // The outer edge in each direction is the ball that reaches furthest that way.
    for (let d = 0; d < around.length; d += 2) {
      const dx = around[d] ?? NaN;
      const dy = around[d + 1] ?? NaN;
      let best = 0;
      let reach = -Infinity;
      for (let i = 0; i < rig.balls.length; i++) {
        const far = (drawn[i * 3] ?? NaN) * dx + (drawn[i * 3 + 1] ?? NaN) * dy + (drawn[i * 3 + 2] ?? NaN);
        if (far > reach) {
          reach = far;
          best = i;
        }
      }
      const radius = drawn[best * 3 + 2] ?? NaN;
      layer.add((drawn[best * 3] ?? NaN) + radius * dx, (drawn[best * 3 + 1] ?? NaN) + radius * dy);
    }
    layer.close();
    for (let i = 0; i < flat.length; i += 3) {
      this.turn(part, flat, i);
      layer.add(this.x, this.y);
    }
    layer.close();
    if (depth <= goat.nearDepth) return;
    out.near.copyLast(layer, 2);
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

  private shares(count: number, at: (i: number) => readonly number[]): Float64Array {
    const { centre, radii } = this.goat;
    const out = new Float64Array(count * 3);
    for (let i = 0; i < count; i++) {
      const [x, y, z] = at(i) as [number, number, number];
      out[i * 3] = (x - centre[0]) / radii[0];
      out[i * 3 + 1] = (centre[1] - y) / radii[1];
      out[i * 3 + 2] = z;
    }
    return out;
  }
}
