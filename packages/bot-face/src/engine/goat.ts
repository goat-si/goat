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

  constructor(rig: FaceRig) {
    const { goat } = rig;
    this.goat = goat;
    this.eyes = new Eyes(rig, goat);
    this.around = directions(goat.ballPoints);
    this.bodyAround = directions(goat.bodyPoints);
    this.parts = goat.parts.map((part) => ({
      rig: part,
      flat: this.shares(part.points.length / 2, (i) => [item(part.points, i * 2), item(part.points, i * 2 + 1), part.z]),
      balls: this.shares(part.balls.length, (i) => item(part.balls, i)),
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
    const [cx, cy] = goat.centre;
    const [rx, ry] = goat.radii;
    this.cosYaw = Math.cos(pose.headYaw * RAD);
    this.sinYaw = Math.sin(pose.headYaw * RAD);
    this.cosPitch = Math.cos(pose.headPitch * RAD);
    this.sinPitch = Math.sin(pose.headPitch * RAD);
    // The head is deeper than it is high by the difference of its radii, so a nod changes its height.
    const high = ry * this.cosPitch;
    const deep = rx * this.sinPitch;
    this.radiusY = Math.sqrt(high * high + deep * deep);

    let nearest = 0;
    for (const part of this.parts) nearest = Math.max(nearest, this.part(out, part, pose));
    out.near.opacity = clamp((nearest - goat.nearDepth) * goat.nearGain, 0, goat.nearMax);

    const { bodyAround } = this;
    for (let i = 0; i < bodyAround.length; i += 2) {
      out.body.add(cx + rx * item(bodyAround, i), cy + this.radiusY * item(bodyAround, i + 1));
    }
    out.body.close();
    this.eyes.draw(out.eyes, art, pose, cx, cy, this.radiusY, null);
  }

  /** Draws the outline of a part's balls and its flat outline, and returns its depth. */
  private part(out: Picture, part: Part, pose: FacePose): number {
    const { goat, drawn, around } = this;
    const { balls, flat, rig } = part;
    const bend = rig.ear ? (rig.side < 0 ? pose.flapLeft : pose.flapRight) * RAD * rig.side : 0;
    let depth = 0;
    for (let i = 0; i < rig.balls.length; i++) {
      this.turn(part, item(balls, i * 3), item(balls, i * 3 + 1), item(balls, i * 3 + 2), bend);
      drawn[i * 3] = this.x;
      drawn[i * 3 + 1] = this.y;
      drawn[i * 3 + 2] = item(rig.balls, i)[3];
      depth += this.z / rig.balls.length;
    }
    const layer = depth < goat.backDepth ? out.back : out.front;
    // The outer edge in each direction is the ball that reaches furthest that way.
    for (let d = 0; d < around.length; d += 2) {
      const dx = item(around, d);
      const dy = item(around, d + 1);
      let best = 0;
      let reach = -Infinity;
      for (let i = 0; i < rig.balls.length; i++) {
        const far = item(drawn, i * 3) * dx + item(drawn, i * 3 + 1) * dy + item(drawn, i * 3 + 2);
        if (far > reach) {
          reach = far;
          best = i;
        }
      }
      const radius = item(drawn, best * 3 + 2);
      layer.add(item(drawn, best * 3) + radius * dx, item(drawn, best * 3 + 1) + radius * dy);
    }
    layer.close();
    for (let i = 0; i < flat.length; i += 3) {
      this.turn(part, item(flat, i), item(flat, i + 1), item(flat, i + 2), bend);
      layer.add(this.x, this.y);
    }
    layer.close();
    if (depth <= goat.nearDepth) return 0;
    out.near.copyLast(layer, 2);
    return depth;
  }

  /** Bends a point of an ear, turns it with the head and puts it on screen in x, y; z is its depth. */
  private turn(part: Part, px: number, py: number, pz: number, bend: number): void {
    const { goat } = this;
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
