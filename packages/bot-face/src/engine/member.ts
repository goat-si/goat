// Parity-Pair: crates/goat2-bot-face/src/member.rs
// A member bot's head: its flat outline puffed up to a depth. Turning narrows it to that depth and swaps the sides
// once it shows its back.
import { type EyeLimit, Eyes, RIM } from "./eyes.ts";
import { directions } from "./goat.ts";
import { RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import { Picture } from "./picture.ts";
import type { FaceRig, RigArt, RigMember } from "./rig.ts";

/** Outline points to each side of a direction that can be nearer to it than the rim is wide. */
const RIM_POINTS = 6;

export class MemberHead implements EyeLimit {
  x = 0;
  y = 0;
  private readonly member: RigMember;
  private readonly depth: number;
  private readonly eyes: Eyes;
  private readonly around: Float64Array;
  /** The outline from the centre, x and y in each direction, for the picture being made. */
  private readonly edge: Float64Array;
  private readonly sector: number;
  private wide = 1;
  private high = 1;

  constructor(rig: FaceRig, member: RigMember) {
    this.member = member;
    this.depth = rig.member.depth;
    this.eyes = new Eyes(rig, member);
    this.around = directions(member.outline.length);
    this.edge = new Float64Array(member.outline.length * 2);
    this.sector = (2 * Math.PI) / member.outline.length;
  }

  picture(): Picture {
    return new Picture(0, 0, this.member.outline.length, 200);
  }

  draw(out: Picture, art: RigArt, pose: FacePose): void {
    const { member, around, edge, depth } = this;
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
      const x = (edge[i * 2] = far * (around[i * 2] ?? NaN) * this.wide);
      const y = (edge[i * 2 + 1] = far * (around[i * 2 + 1] ?? NaN) * this.high);
      out.body.add(centre[0] + x, centre[1] + y);
    }
    out.body.close();
    out.near.opacity = 0;
    this.eyes.atX = centre[0] + (ball.centre[0] - centre[0]) * cosYaw;
    this.eyes.atY = centre[1] + (ball.centre[1] - centre[1]) * cosPitch - pose.rise;
    this.eyes.radiusY = ball.radii[1];
    this.eyes.draw(out.eyes, art, pose, this);
  }

  /**
   * Seen from the centre the outline is one distance per direction, so pulling a point straight in clips a contour to
   * it: the part outside folds onto the rim's inner edge and covers nothing. A disc as wide as the rim around the point
   * may touch the outline, never cross it, so the rim is as wide at a slope or a notch as anywhere.
   */
  hold(): boolean {
    const { edge, member } = this;
    const { centre } = member;
    const count = member.outline.length;
    const x = this.x - centre[0];
    const y = this.y - centre[1];
    const length = Math.sqrt(x * x + y * y);
    const from = Math.floor(Math.atan2(y / this.high, x / this.wide) / this.sector) + count;
    const alongX = x / length;
    const alongY = y / length;
    let far = length;
    for (let i = from - RIM_POINTS; i <= from + RIM_POINTS + 1; i++) {
      const at = (i % count) * 2;
      const px = edge[at] ?? NaN;
      const py = edge[at + 1] ?? NaN;
      const along = px * alongX + py * alongY;
      // Most of the outline is too far out to matter.
      if (along - RIM >= far) continue;
      const across = px * alongY - py * alongX;
      const room = RIM * RIM - across * across;
      if (room > 0) far = Math.min(far, along - Math.sqrt(room));
    }
    if (far >= length) return true;
    this.x = centre[0] + alongX * far;
    this.y = centre[1] + alongY * far;
    return false;
  }
}
