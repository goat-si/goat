// Parity-Pair: crates/goat2-bot-face/src/eyes.rs
// Eyes and mouth: flat art laid on an ellipsoid that turns with the gaze.
import { clamp, RAD } from "./math.ts";
import type { FacePose } from "./motion.ts";
import type { Layer } from "./picture.ts";
import type { FaceRig, RigArt, RigEye, RigFace, RigMouth, RigPoints } from "./rig.ts";

/** The head an eye must stay inside. */
export interface EyeLimit {
  /** Moves the point (x, y) to the inner edge of the rim when it is outside it, and says whether it was inside. */
  hold(): boolean;
  x: number;
  y: number;
}

/**
 * Eyes and mouth end this far inside the head, in face units, so a turning head keeps its colour all around them. At
 * rest every one of them is further in than this.
 */
export const RIM = 0.36;

/** A mark that the rim cuts down to less than this area, in square face units, is too thin to be a clean line. */
const TRACE = 0.15;

/** A sleeping mouth narrower than this share is shut. */
const MOUTH_SHUT = 0.02;

/** How often the mouth is measured at most, to find how far the face has to move up. */
const RISES = 3;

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
  // Numbers travel in fields, not arguments: a call that is not inlined allocates for every number it gets.
  /** Where the ball is drawn this time. The head sets these before draw(). */
  atX = 0;
  atY = 0;
  radiusY = 1;
  private artX = 0;
  private artY = 0;
  private grow = 1;
  private limit: EyeLimit | null = null;
  /** How far the face is moved up, and how much further it would have to go for the rim to leave the mouth whole. */
  private rise = 0;
  private short = 0;
  /** Whether any point of the mark can be seen, and whether any is hidden. */
  private seen = false;
  private cut = false;
  /** How many numbers of the mark to go through. Hidden points before the first one that can be seen come last. */
  private todo = 0;

  constructor(rig: FaceRig, face: RigFace) {
    this.rig = rig;
    this.face = face;
    this.leadSine = Math.sin(rig.follow.leadYaw * RAD);
    this.middleX = (face.eyes[0][0] + face.eyes[1][0]) / 2;
    this.middleY = face.eyes[0][1];
  }

  draw(layer: Layer, art: RigArt, pose: FacePose, limit: EyeLimit | null): void {
    this.cosYaw = Math.cos(pose.gazeYaw * RAD);
    this.sinYaw = Math.sin(pose.gazeYaw * RAD);
    this.cosPitch = Math.cos(pose.gazePitch * RAD);
    this.sinPitch = Math.sin(pose.gazePitch * RAD);
    this.limit = limit;
    // -1 to 1: how far the eyes lead to the left or right while they are round.
    const lead = clamp(this.sinYaw / this.leadSine, -1, 1) * pose.round * this.rig.follow.lead;
    layer.opacity = art.opacity;
    // A face whose mouth the edge below would cut moves up as a whole, so its marks keep their distances. In a full turn
    // the mouth slides behind the edge like the eyes.
    const facing = clamp(3 * this.cosYaw * this.cosPitch - 1.5, 0, 1);
    this.rise = 0;
    this.short = limit === null || art.mouth === null ? 0 : facing;
    for (let i = 0; i < RISES && this.short > 0; i++) {
      this.short = 0;
      if (art.mouth !== null) this.mouth(null, art.mouth, pose);
      this.rise += this.short * facing;
    }
    this.grow = 1 + Math.max(0, -lead);
    this.eye(layer, art.left, this.face.eyes[0], pose);
    this.grow = 1 + Math.max(0, lead);
    this.eye(layer, art.right, this.face.eyes[1], pose);
    if (art.mouth !== null) this.mouth(layer, art.mouth, pose);
  }

  private eye(layer: Layer, eye: RigEye, centre: readonly [number, number], pose: FacePose): void {
    const { points, round, pivot } = eye;
    const px = pivot[0];
    const py = pivot[1];
    const scale = round === null ? 1 : this.grow;
    this.start(points);
    for (let k = 0; k < this.todo && (this.seen || k < points.length); k += 2) {
      const i = k % points.length;
      let x = (points[i] ?? NaN) - px;
      let y = (points[i + 1] ?? NaN) - py;
      if (round !== null && pose.round > 0) {
        x += (((round[i] ?? NaN) - px) * this.face.roundScale - x) * pose.round;
        y += (((round[i + 1] ?? NaN) - py) * this.face.roundScale - y) * pose.round;
      }
      this.artX = centre[0] + px + x * scale;
      this.artY = centre[1] + py + y * scale * pose.open;
      this.lay(layer);
    }
    this.end(layer);
  }

  private mouth(layer: Layer | null, mouth: RigMouth, pose: FacePose): void {
    if (mouth.breath && pose.mouth < MOUTH_SHUT) return;
    const points: RigPoints = mouth.points;
    const px = mouth.pivot[0];
    const py = mouth.pivot[1];
    const middleY = this.middleY + Math.min(0, this.sinPitch) * (this.face.mouthLift ?? 0);
    const wide = mouth.breath ? pose.mouth : 1;
    const high = mouth.breath ? pose.mouth : 1 - this.rig.blink.mouth * (1 - pose.open);
    this.start(points);
    for (let k = 0; k < this.todo && (this.seen || k < points.length); k += 2) {
      const i = k % points.length;
      this.artX = this.middleX + px + ((points[i] ?? NaN) - px) * wide;
      this.artY = middleY + py + ((points[i + 1] ?? NaN) - py) * high;
      this.lay(layer);
    }
    if (layer !== null) this.end(layer);
  }

  private start(points: RigPoints): void {
    this.seen = this.cut = false;
    this.todo = points.length;
  }

  /** Puts a point of the flat art on the ball, turns it, and keeps it at the rim once it is behind. */
  private lay(layer: Layer | null): void {
    const { centre, radii } = this.face.ball;
    let x = (this.artX - centre[0]) / radii[0];
    let y = (centre[1] - this.artY) / radii[1];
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
    let inside = depth * this.cosYaw - x * this.sinYaw > 0;
    // GOAT's ball is its head. A member's outline sets its own limit.
    const edge = this.limit === null ? 1 - RIM / radii[0] : 1;
    const far = Math.sqrt(side * side + height * height) || 1;
    if (!inside || far > edge) {
      side *= edge / far;
      height *= edge / far;
      inside = false;
    }
    let outX = this.atX + radii[0] * side;
    let outY = this.atY - this.radiusY * height - this.rise;
    if (this.limit !== null) {
      this.limit.x = outX;
      this.limit.y = outY;
      const held = !this.limit.hold();
      if (held && inside) this.short = Math.max(this.short, outY - this.limit.y);
      inside &&= !held;
      outX = this.limit.x;
      outY = this.limit.y;
    }
    if (inside) this.seen = true;
    else this.cut = true;
    if (this.seen) layer?.add(outX, outY, !inside);
    else this.todo += 2;
  }

  private end(layer: Layer): void {
    layer.close(this.cut ? TRACE : 0);
  }
}
