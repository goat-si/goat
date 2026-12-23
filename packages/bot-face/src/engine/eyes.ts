// Eyes and mouth: flat art laid on an ellipsoid that turns with the gaze.
import { clamp, item, RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import type { Layer } from "./picture.ts";
import type { FaceRig, RigArt, RigEye, RigFace, RigMouth, RigPoints } from "./rig.ts";

/** The outline an eye must stay inside. */
export interface EyeLimit {
  /** Moves the point (x, y) onto the outline when it is outside, and says whether it was inside. */
  hold(): boolean;
  x: number;
  y: number;
}

/** A sleeping mouth narrower than this share is shut. */
const MOUTH_SHUT = 0.02;

export class Eyes {
  private readonly rig: FaceRig;
  private readonly face: RigFace;
  private readonly leadSine: number;
  /** Middle of the two eye centres, where the mouth belongs. */
  private readonly middleX: number;
  private readonly middleY: number;

  // The turn of the ball and where it is drawn, for the picture being made.
  private cosYaw = 1;
  private sinYaw = 0;
  private cosPitch = 1;
  private sinPitch = 0;
  private atX = 0;
  private atY = 0;
  private radiusY = 1;
  private limit: EyeLimit | null = null;
  private seen = false;

  constructor(rig: FaceRig, face: RigFace) {
    this.rig = rig;
    this.face = face;
    this.leadSine = Math.sin(rig.follow.leadYaw * RAD);
    this.middleX = (face.eyes[0][0] + face.eyes[1][0]) / 2;
    this.middleY = face.eyes[0][1];
  }

  /** atX, atY and radiusY say where the ball is drawn this time. */
  draw(layer: Layer, art: RigArt, pose: FacePose, atX: number, atY: number, radiusY: number, limit: EyeLimit | null): void {
    this.cosYaw = Math.cos(pose.gazeYaw * RAD);
    this.sinYaw = Math.sin(pose.gazeYaw * RAD);
    this.cosPitch = Math.cos(pose.gazePitch * RAD);
    this.sinPitch = Math.sin(pose.gazePitch * RAD);
    this.atX = atX;
    this.atY = atY;
    this.radiusY = radiusY;
    this.limit = limit;
    // -1 to 1: how far the eyes lead to the left or right while they are round.
    const lead = clamp(this.sinYaw / this.leadSine, -1, 1) * pose.round * this.rig.follow.lead;
    layer.opacity = art.opacity;
    this.eye(layer, art.left, this.face.eyes[0], pose, 1 + Math.max(0, -lead));
    this.eye(layer, art.right, this.face.eyes[1], pose, 1 + Math.max(0, lead));
    if (art.mouth !== null) this.mouth(layer, art.mouth, pose);
  }

  private eye(layer: Layer, eye: RigEye, centre: readonly [number, number], pose: FacePose, grow: number): void {
    const { points, round, pivot } = eye;
    const [px, py] = pivot;
    const scale = round === null ? 1 : grow;
    this.seen = false;
    for (let i = 0; i < points.length; i += 2) {
      let x = item(points, i) - px;
      let y = item(points, i + 1) - py;
      if (round !== null && pose.round > 0) {
        x += ((item(round, i) - px) * this.face.roundScale - x) * pose.round;
        y += ((item(round, i + 1) - py) * this.face.roundScale - y) * pose.round;
      }
      this.lay(layer, centre[0] + px + x * scale, centre[1] + py + y * scale * pose.open);
    }
    this.end(layer);
  }

  private mouth(layer: Layer, mouth: RigMouth, pose: FacePose): void {
    if (mouth.breath && pose.mouth < MOUTH_SHUT) return;
    const points: RigPoints = mouth.points;
    const [px, py] = mouth.pivot;
    const wide = mouth.breath ? pose.mouth : 1;
    const high = mouth.breath ? pose.mouth : 1 - this.rig.blink.mouth * (1 - pose.open);
    this.seen = false;
    for (let i = 0; i < points.length; i += 2) {
      this.lay(layer, this.middleX + px + (item(points, i) - px) * wide, this.middleY + py + (item(points, i + 1) - py) * high);
    }
    this.end(layer);
  }

  /** Puts a point of the flat art on the ball, turns it, and keeps it at the edge once it is behind. */
  private lay(layer: Layer, artX: number, artY: number): void {
    const { centre, radii } = this.face.ball;
    let x = (artX - centre[0]) / radii[0];
    let y = (centre[1] - artY) / radii[1];
    const length = Math.sqrt(x * x + y * y);
    if (length > 1) {
      x /= length;
      y /= length;
    }
    const z = Math.sqrt(Math.max(0, 1 - x * x - y * y));
    const up = y * this.cosPitch + z * this.sinPitch;
    const depth = z * this.cosPitch - y * this.sinPitch;
    let side = x * this.cosYaw + depth * this.sinYaw;
    let height = up;
    const front = depth * this.cosYaw - x * this.sinYaw > 0;
    if (!front) {
      const edge = Math.sqrt(side * side + height * height) || 1;
      side /= edge;
      height /= edge;
    }
    let outX = this.atX + radii[0] * side;
    let outY = this.atY - this.radiusY * height;
    let inside = true;
    if (this.limit !== null) {
      this.limit.x = outX;
      this.limit.y = outY;
      inside = this.limit.hold();
      outX = this.limit.x;
      outY = this.limit.y;
    }
    if (front && inside) this.seen = true;
    layer.add(outX, outY);
  }

  private end(layer: Layer): void {
    if (this.seen) layer.close();
    else layer.drop();
  }
}
