// The reusable buffers behind a FaceFrame. Contours are written point by point; nothing is allocated once every
// combination of parts has been seen.
import type { FaceFrame, FaceLayer, FaceLayerRole } from "./types.ts";
import { item } from "./math.ts";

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

  add(x: number, y: number): void {
    this.allPoints[this.used * 2] = x;
    this.allPoints[this.used * 2 + 1] = y;
    this.used++;
  }

  /** Ends the contour and makes it run clockwise on screen. */
  close(): void {
    const { allPoints: p, start, used } = this;
    let area = 0;
    for (let i = start, last = used - 1; i < used; last = i++) {
      area += item(p, last * 2) * item(p, i * 2 + 1) - item(p, i * 2) * item(p, last * 2 + 1);
    }
    if (area < 0) {
      for (let a = start, b = used - 1; a < b; a++, b--) {
        const x = item(p, a * 2);
        const y = item(p, a * 2 + 1);
        p[a * 2] = item(p, b * 2);
        p[a * 2 + 1] = item(p, b * 2 + 1);
        p[b * 2] = x;
        p[b * 2 + 1] = y;
      }
    }
    this.allEnds[this.contours++] = used;
    this.start = used;
  }

  /** Forgets the points added since the last close. */
  drop(): void {
    this.used = this.start;
  }

  /** Copies the last contours of another layer. */
  copyLast(from: Layer, contours: number): void {
    const first = from.contours - contours;
    for (let c = first; c < from.contours; c++) {
      const start = c === 0 ? 0 : item(from.allEnds, c - 1);
      const end = item(from.allEnds, c);
      this.allPoints.set(from.allPoints.subarray(start * 2, end * 2), this.used * 2);
      this.used += end - start;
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
