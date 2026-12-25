// Parity-Pair: crates/goat2-bot-face/src/engine.rs
import { GoatHead } from "./goat.ts";
import { MemberHead } from "./member.ts";
import { RAD } from "./math.ts";
import { type FacePose, FaceMotion, newPose, restPose } from "./motion.ts";
import type { Picture } from "./picture.ts";
import { FACE_RIG, type FaceRig, type RigFace, type RigMember } from "./rig.ts";
import type { FaceEngine, FaceEngineOptions, FaceFrame, FaceMove, FaceState } from "./types.ts";

/** The middle of the face, which squash and zoom keep in place. */
const MIDDLE_X = 12;

/** The engine behind createFaceEngine. The golden file and the tests also read its pose. */
export class Face implements FaceEngine {
  private readonly rig: FaceRig;
  private readonly isGoat: boolean;
  private readonly face: RigFace;
  private readonly head: GoatHead | MemberHead;
  private readonly motion: FaceMotion;
  private readonly now = newPose();
  private readonly still = newPose();
  private readonly moving: Picture;
  private resting: Picture | null = null;

  constructor(options: FaceEngineOptions, rig: FaceRig = FACE_RIG) {
    this.rig = rig;
    this.isGoat = options.rig === "goat";
    let rise: RigMember["rise"];
    if (options.rig === "goat") {
      this.face = rig.goat;
      this.head = new GoatHead(rig);
    } else {
      const member = rig.member.shapes[options.rig];
      this.face = member;
      rise = member.rise;
      this.head = new MemberHead(rig, member);
    }
    this.motion = new FaceMotion(rig, this.isGoat, options.seed, options.sizePx, options.state, rise);
    this.moving = this.head.picture();
  }

  setState(state: FaceState): void {
    this.motion.setState(state);
  }
  setSize(sizePx: number): void {
    this.motion.setSize(sizePx);
  }
  play(move: FaceMove): void {
    this.motion.play(move);
  }
  lookAt(x: number, y: number, holdMs: number): void {
    this.motion.lookAt(x, y, holdMs);
  }
  setHover(on: boolean): void {
    this.motion.setHover(on);
  }
  tap(): void {
    this.motion.tap();
  }
  dragStart(): void {
    this.motion.dragStart();
  }
  dragBy(dxPx: number, dyPx: number, dtMs: number): void {
    this.motion.dragBy(dxPx, dyPx, dtMs);
  }
  dragEnd(): void {
    this.motion.dragEnd();
  }
  advance(dtMs: number): void {
    this.motion.advance(dtMs);
  }
  nextWakeMs(): number {
    return this.motion.nextWakeMs();
  }

  /** The numbers frame() draws. Valid until the next call. */
  pose(): Readonly<FacePose> {
    return this.motion.read(this.now);
  }

  frame(): FaceFrame {
    return this.draw(this.moving, this.motion.read(this.now));
  }

  rest(): FaceFrame {
    this.resting ??= this.head.picture();
    return this.draw(this.resting, restPose(this.rig, this.motion.currentState, this.still));
  }

  private draw(out: Picture, pose: FacePose): FaceFrame {
    const art = (this.isGoat ? undefined : this.rig.memberArt[pose.art]) ?? this.rig.art[pose.art];
    out.clear();
    this.head.draw(out, art, pose);
    out.finish();
    out.lift = Math.max(0, -pose.ty);

    // Roll around the head, then squash and zoom from the ground, then move.
    const { rollCentre, groundY } = this.face;
    const cx = rollCentre[0];
    const cy = rollCentre[1];
    const cos = Math.cos(pose.roll * RAD);
    const sin = Math.sin(pose.roll * RAD);
    const wide = (1 - (pose.sq - 1) * this.rig.follow.squashWiden) * pose.zoom;
    const high = pose.sq * pose.zoom;
    const { transform } = out;
    transform[0] = wide * cos;
    transform[1] = high * sin;
    transform[2] = -wide * sin;
    transform[3] = high * cos;
    transform[4] = MIDDLE_X + pose.tx + wide * (cx - cos * cx + sin * cy - MIDDLE_X);
    transform[5] = groundY + pose.ty + high * (cy - sin * cx - cos * cy - groundY);
    return out;
  }
}

export function createFaceEngine(options: FaceEngineOptions): FaceEngine {
  return new Face(options);
}
