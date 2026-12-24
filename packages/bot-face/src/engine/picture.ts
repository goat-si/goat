// Parity-Pair: crates/goat2-bot-face/src/picture.rs
// The reusable buffers behind a FaceFrame. Contours are written point by point; nothing is allocated once every
// combination of parts has been seen.
import type { FaceFrame, FaceLayer, FaceLayerRole } from "./types.ts";

export class Layer implements FaceLayer {
  readonly role: FaceLayerRole;
  opacity = 1;
  points: Float32Array;
  ends: Uint16Array;
  private readonly allPoints: Float32Array;
  private readonly allEnds: Uint16Array;
  /** Views of the first n points or contours, kept so a steady face allocates nothing. */
  private readonly pointViews = new Map<number, Float32Array>();
  private readonly endViews = new Map<number, Uint16Array>();
  private used = 0;
  private contours = 0;
  private start = 0;
  /** Folded points at the end of the contour. */
  private folds = 0;

  constructor(role: FaceLayerRole, maxPoints: number, maxContours: number) {
    this.role = role;
    this.allPoints = new Float32Array(maxPoints * 2);
    this.allEnds = new Uint16Array(maxContours);
    this.points = this.allPoints.subarray(0, 0);
    this.ends = this.allEnds.subarray(0, 0);
  }

  clear(): void {
    this.used = this.contours = this.start = 0;
  }

  /**
   * A folded point lies on an edge that hides it. Where folded points turn back, the way there and back covers nothing
   * but would leave a dotted line, so both are taken out.
   */
  add(x: number, y: number, folded = false): void {
    const p = this.allPoints;
    while (folded && this.folds > 1) {
      const at = this.used * 2;
      const lastX = p[at - 2] ?? NaN;
      const lastY = p[at - 1] ?? NaN;
      if ((lastX - (p[at - 4] ?? NaN)) * (x - lastX) + (lastY - (p[at - 3] ?? NaN)) * (y - lastY) >= 0) break;
      this.used--;
      this.folds--;
    }
    this.folds = folded ? this.folds + 1 : 0;
    this.allPoints[this.used * 2] = x;
    this.allPoints[this.used * 2 + 1] = y;
    this.used++;
  }

  /** Ends the contour and makes it run clockwise on screen, or forgets it when its area is below the least one. */
  close(least = 0): void {
    const { allPoints: p, start, used } = this;
    let area = 0;
    for (let i = start, last = used - 1; i < used; last = i++) {
      area += (p[last * 2] ?? NaN) * (p[i * 2 + 1] ?? NaN) - (p[i * 2] ?? NaN) * (p[last * 2 + 1] ?? NaN);
    }
    if (Math.abs(area) < 2 * least) {
      this.used = start;
      return;
    }
    if (area < 0) {
      for (let a = start, b = used - 1; a < b; a++, b--) {
        const x = p[a * 2] ?? NaN;
        const y = p[a * 2 + 1] ?? NaN;
        p[a * 2] = p[b * 2] ?? NaN;
        p[a * 2 + 1] = p[b * 2 + 1] ?? NaN;
        p[b * 2] = x;
        p[b * 2 + 1] = y;
      }
    }
    this.allEnds[this.contours++] = used;
    this.start = used;
  }

  /** Copies the last contours of another layer. */
  copyLast(from: Layer, contours: number): void {
    const first = from.contours - contours;
    for (let c = first; c < from.contours; c++) {
      const start = c === 0 ? 0 : (from.allEnds[c - 1] ?? NaN);
      const end = from.allEnds[c] ?? NaN;
      // A loop, because set() would need a new view of the source each time.
      for (let i = start; i < end; i++) this.add(from.allPoints[i * 2] ?? NaN, from.allPoints[i * 2 + 1] ?? NaN);
      this.allEnds[this.contours++] = this.used;
    }
    this.start = this.used;
  }

  finish(): void {
    let points = this.pointViews.get(this.used);
    if (points === undefined) this.pointViews.set(this.used, (points = this.allPoints.subarray(0, this.used * 2)));
    let ends = this.endViews.get(this.contours);
    if (ends === undefined) this.endViews.set(this.contours, (ends = this.allEnds.subarray(0, this.contours)));
    this.points = points;
    this.ends = ends;
  }
}

export class Picture implements FaceFrame {
  readonly transform: [number, number, number, number, number, number] = [1, 0, 0, 1, 0, 0];
  readonly back: Layer;
  readonly body: Layer;
  readonly eyes: Layer;
  readonly front: Layer;
  readonly near: Layer;
  readonly layers: readonly Layer[];
  lift = 0;

  constructor(partPoints: number, partContours: number, bodyPoints: number, eyePoints: number) {
    this.back = new Layer("back", partPoints, partContours);
    this.body = new Layer("body", bodyPoints, 1);
    this.eyes = new Layer("eyes", eyePoints, 3);
    this.front = new Layer("front", partPoints, partContours);
    this.near = new Layer("near", partPoints, partContours);
    this.layers = [this.back, this.body, this.eyes, this.front, this.near];
  }

  clear(): void {
    for (const layer of this.layers) layer.clear();
  }

  finish(): void {
    for (const layer of this.layers) layer.finish();
  }
}
