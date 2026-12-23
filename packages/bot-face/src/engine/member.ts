// Parity-Pair: crates/goat2-bot-face/src/member.rs
// A member bot's head: its flat outline puffed up to a depth. Turning narrows it to that depth and swaps the sides
// once it shows its back.
import { type EyeLimit, Eyes } from "./eyes.ts";
import { directions } from "./goat.ts";
import { RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import { Picture } from "./picture.ts";
import type { FaceRig, RigArt, RigMember } from "./rig.ts";

export class MemberHead implements EyeLimit {
  x = 0;
  y = 0;
  private readonly member: RigMember;
  private readonly depth: number;
  private readonly eyes: Eyes;
  private readonly around: Float64Array;
  /** Distance to the outline in each direction, for the picture being made. */
  private readonly reach: Float64Array;
  private readonly sector: number;
  private readonly sectorSine: number;
  private wide = 1;
  private high = 1;

  constructor(rig: FaceRig, member: RigMember) {
    this.member = member;
    this.depth = rig.member.depth;
    this.eyes = new Eyes(rig, member);
    this.around = directions(member.outline.length);
    this.reach = new Float64Array(member.outline.length);
    this.sector = (2 * Math.PI) / member.outline.length;
    this.sectorSine = Math.sin(this.sector);
  }

  picture(): Picture {
    return new Picture(0, 0, this.member.outline.length, 200);
  }

  draw(out: Picture, art: RigArt, pose: FacePose): void {
    const { member, around, reach, depth } = this;
    const { outline, centre, ball } = member;
    const cosYaw = Math.cos(pose.headYaw * RAD);
    const sinYaw = Math.sin(pose.headYaw * RAD);
    const cosPitch = Math.cos(pose.headPitch * RAD);
    const sinPitch = Math.sin(pose.headPitch * RAD);
    this.wide = Math.sqrt(cosYaw * cosYaw + depth * depth * sinYaw * sinYaw);
    this.high = Math.sqrt(cosPitch * cosPitch + depth * depth * sinPitch * sinPitch);
    // 0 from the front, 1 from behind: how much of the mirrored outline shows.
    const swapSides = (1 - cosYaw) / 2;
    const swapEnds = (1 - cosPitch) / 2;
    const count = outline.length;
    for (let i = 0; i < count; i++) {
      const sideways = (count + count / 2 - i) % count;
      const upsideDown = (count - i) % count;
      const both = (i + count / 2) % count;
      const upright = (outline[i] ?? NaN) + ((outline[sideways] ?? NaN) - (outline[i] ?? NaN)) * swapSides;
      const turned = (outline[upsideDown] ?? NaN) + ((outline[both] ?? NaN) - (outline[upsideDown] ?? NaN)) * swapSides;
      const far = upright + (turned - upright) * swapEnds;
      reach[i] = far;
      out.body.add(centre[0] + far * (around[i * 2] ?? NaN) * this.wide, centre[1] + far * (around[i * 2 + 1] ?? NaN) * this.high);
    }
    out.body.close();
    out.near.opacity = 0;
    this.eyes.atX = centre[0] + (ball.centre[0] - centre[0]) * cosYaw;
    this.eyes.atY = centre[1] + (ball.centre[1] - centre[1]) * cosPitch;
    this.eyes.radiusY = ball.radii[1];
    this.eyes.draw(out.eyes, art, pose, this);
  }

  /**
   * Seen from the centre the outline is one distance per direction, so pulling a point straight in clips a contour to
   * it: the part outside folds onto the outline and covers nothing.
   */
  hold(): boolean {
    const { centre } = this.member;
    const count = this.reach.length;
    const x = (this.x - centre[0]) / this.wide;
    const y = (this.y - centre[1]) / this.high;
    const length = Math.sqrt(x * x + y * y);
    if (length === 0) return true;
    let angle = Math.atan2(y, x);
    if (angle < 0) angle += 2 * Math.PI;
    const from = Math.min(count - 1, Math.floor(angle / this.sector));
    const into = angle - from * this.sector;
    const a = this.reach[from] ?? NaN;
    const b = this.reach[(from + 1) % count] ?? NaN;
    // Where the ray meets the straight line between the two outline points.
    const edge = (a * b * this.sectorSine) / (a * Math.sin(into) + b * Math.sin(this.sector - into));
    if (length <= edge) return true;
    this.x = centre[0] + (this.x - centre[0]) * (edge / length);
    this.y = centre[1] + (this.y - centre[1]) * (edge / length);
    return false;
  }
}
