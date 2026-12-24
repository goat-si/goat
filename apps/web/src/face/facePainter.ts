// Draws the engine's frames on a canvas over the still face, with the same colours (PRD 2026-12-23-bot-face-3d, section
// 4.2, and StillFace, GoatBotFace and MemberFace for the still ones). It keeps its canvas, gradients and buffers.
import type { FaceRig } from "@goat2/bot-face/engine";
import { type FaceFrame, type FaceLayer, faceSizeRule } from "@goat2/bot-face/engine/still";
import type { FaceInks, FacePicture, FaceSheet } from "./faceWire.ts";

type Matrix = readonly [number, number, number, number, number, number];

/** Points that moved less than this many device pixels look the same. */
const SAME_PX = 0.05;

interface Paints {
  /** A flat colour under the light, or null when the light itself is opaque. */
  readonly base: string | null;
  readonly dome: CanvasGradient;
  readonly domeBox: Matrix;
  readonly sheen: CanvasGradient;
  readonly sheenBox: Matrix;
  readonly edge: CanvasGradient | null;
  readonly edgeBox: Matrix;
  readonly eyes: string;
  readonly near: string;
  readonly nearShare: number;
  readonly ground: CanvasGradient;
  /** Middle and radii of the shadow. */
  readonly groundAt: readonly [number, number, number];
}

export class FacePainter {
  private readonly canvas: OffscreenCanvas;
  private readonly context: OffscreenCanvasRenderingContext2D;
  private readonly rig: FaceRig;
  private sheet: FaceSheet;
  private paints: Paints;
  private grounded: boolean;
  /** Transform, layer opacities and points of the picture on the canvas. */
  private drawn = new Float32Array(2048);
  private drawnLength = -1;
  /** Face units of the frame being drawn to device pixels. */
  private readonly at: [number, number, number, number, number, number] = [1, 0, 0, 1, 0, 0];

  constructor(rig: FaceRig, canvas: OffscreenCanvas, picture: FacePicture, inks: FaceInks, sheet: FaceSheet) {
    const context = canvas.getContext("2d");
    if (context === null) throw new Error("This browser gave no 2D canvas.");
    this.canvas = canvas;
    this.context = context;
    this.rig = rig;
    this.sheet = sheet;
    this.paints = this.mix(picture, inks);
    this.grounded = faceSizeRule(picture.size).name === "hero";
  }

  /** Takes a new size, colour or theme. The next draw is a full one. */
  refresh(picture: FacePicture, inks: FaceInks, sheet: FaceSheet): void {
    const { canvas } = this;
    if (canvas.width !== sheet.width) canvas.width = sheet.width;
    if (canvas.height !== sheet.height) canvas.height = sheet.height;
    this.sheet = sheet;
    this.paints = this.mix(picture, inks);
    this.grounded = faceSizeRule(picture.size).name === "hero";
    this.forget();
  }

  /** The next draw is a full one, whatever the canvas showed. */
  forget(): void {
    this.drawnLength = -1;
  }

  private mix({ rig, color }: FacePicture, inks: FaceInks): Paints {
    const { context } = this;
    const light = (stops: readonly (readonly [number, string])[], fx = 0, fy = 0) => {
      const gradient = context.createRadialGradient(fx, fy, 0, 0, 0, 1);
      for (const [at, stop] of stops) gradient.addColorStop(at, stop);
      return gradient;
    };
    const edge = inks.edge === null ? null : light([[0.55, "rgb(255 255 255 / 0)"], [1, inks.edge]]);
    const ground = light([[0, inks.ground], [1, "transparent"]]);
    if (rig === "goat") {
      const stops = color === null
        ? ([[0, inks.high], [0.48, inks.middle], [1, inks.core]] as const)
        : ([[0, "rgb(255 255 255 / 0.18)"], [0.48, "rgb(255 255 255 / 0)"], [1, "rgb(0 0 0 / 0.22)"]] as const);
      return {
        base: color,
        dome: light(stops, -0.03, -0.06),
        domeBox: [12.7, 0, 0, 11.2, 9.75, 8.55],
        sheen: light([[0, inks.sheen], [1, "transparent"]]),
        sheenBox: [9.99, 0, 0, 8.91, 14.22, 17.79],
        edge,
        edgeBox: [6.5, 0, 0, 7.1, 12, 13],
        eyes: color === null ? inks.eyes : "#FFFFFF",
        near: color === null ? inks.near : "#FFFFFF",
        nearShare: color === null ? 1 : 0.12,
        ground,
        groundAt: [21.2, 6.2, 1.3],
      };
    }
    // The box of the shape's outline carries its light, as objectBoundingBox does in the still SVG.
    const { outline, centre } = this.rig.member.shapes[rig];
    let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
    outline.forEach((reach, i) => {
      const angle = (2 * Math.PI * i) / outline.length;
      const x = centre[0] + reach * Math.cos(angle);
      const y = centre[1] + reach * Math.sin(angle);
      x0 = Math.min(x0, x);
      x1 = Math.max(x1, x);
      y0 = Math.min(y0, y);
      y1 = Math.max(y1, y);
    });
    const box = (cx: number, cy: number, r: number): Matrix => [r * (x1 - x0), 0, 0, r * (y1 - y0), x0 + cx * (x1 - x0), y0 + cy * (y1 - y0)];
    return {
      base: color,
      dome: light([[0, "rgb(255 255 255 / 0.2)"], [0.48, "rgb(255 255 255 / 0)"], [1, "rgb(0 0 0 / 0.22)"]], -0.02 / 0.68, -0.04 / 0.68),
      domeBox: box(0.38, 0.3, 0.68),
      sheen: light([[0, "rgb(255 255 255 / 0.1)"], [1, "rgb(255 255 255 / 0)"]]),
      sheenBox: box(0.62, 0.86, 0.54),
      edge,
      edgeBox: box(0.5, 0.5, 0.5),
      eyes: inks.memberEyes,
      near: "#FFFFFF",
      nearShare: 0,
      ground,
      groundAt: [21, 6, 1.25],
    };
  }

  /** True when the frame would look like the picture that is already there. Notes the frame when it would not. */
  private same(frame: FaceFrame): boolean {
    const { drawn } = this;
    let at = 0;
    let same = this.drawnLength > 0;
    const limit = SAME_PX / this.sheet.scale;
    // A change in the matrix moves a point by up to 24 units times it.
    frame.transform.forEach((value, i) => {
      if (Math.abs(value - (drawn[at] ?? 0)) > (i < 4 ? limit / 24 : limit)) same = false;
      at++;
    });
    for (const { opacity, points } of frame.layers) {
      if (Math.abs(opacity - (drawn[at] ?? 0)) > 0.004 || points.length !== drawn[at + 1]) same = false;
      at += 2 + points.length;
    }
    if (same) {
      at = 6;
      for (const { points } of frame.layers) {
        at += 2;
        for (let i = 0; i < points.length; i++, at++) {
          if (Math.abs((points[i] ?? 0) - (drawn[at] ?? 0)) > limit) return this.note(frame, at);
        }
      }
      return true;
    }
    return this.note(frame, at);
  }

  private note(frame: FaceFrame, length: number): false {
    const total = frame.layers.reduce((sum, layer) => sum + 2 + layer.points.length, 6);
    if (this.drawn.length < total) this.drawn = new Float32Array(Math.max(total, length));
    this.drawn.set(frame.transform);
    let at = 6;
    for (const { opacity, points } of frame.layers) {
      this.drawn[at] = opacity;
      this.drawn[at + 1] = points.length;
      this.drawn.set(points, at + 2);
      at += 2 + points.length;
    }
    this.drawnLength = total;
    return false;
  }

  /** Draws the frame, unless it would look the same. */
  draw(frame: FaceFrame): boolean {
    if (this.same(frame)) return false;
    const { context, canvas, paints } = this;
    const { scale, x, y } = this.sheet;
    const [back, body, eyes, front, near] = frame.layers as readonly [FaceLayer, FaceLayer, FaceLayer, FaceLayer, FaceLayer];
    context.setTransform(1, 0, 0, 1, 0, 0);
    context.clearRect(0, 0, canvas.width, canvas.height);
    if (this.grounded) this.shadow(frame.lift);

    const [a, b, c, d, e, f] = frame.transform;
    const { at } = this;
    at[0] = a * scale;
    at[1] = b * scale;
    at[2] = c * scale;
    at[3] = d * scale;
    at[4] = e * scale + x;
    at[5] = f * scale + y;
    this.place();
    // Contours all run the same way, so one nonzero fill joins the head without a seam.
    context.beginPath();
    this.trace(back);
    this.trace(body);
    this.trace(front);
    this.light(paints.dome, paints.domeBox, paints.base);
    if (near.points.length > 0 && near.opacity > 0) {
      this.nearer(near);
      context.beginPath();
      this.trace(back);
      this.trace(body);
      this.trace(front);
    }
    this.sheen();

    context.globalAlpha = eyes.opacity;
    context.fillStyle = paints.eyes;
    context.beginPath();
    this.trace(eyes);
    context.fill();
    context.globalAlpha = 1;
    // Horns and ears that pass in front of an eye cover it again.
    if (covers(front, eyes)) {
      context.beginPath();
      this.trace(front);
      this.light(paints.dome, paints.domeBox, paints.base);
      this.nearer(near);
      context.beginPath();
      this.trace(front);
      this.sheen();
    }
    return true;
  }

  private trace({ points, ends }: FaceLayer): void {
    const { context } = this;
    let i = 0;
    for (const end of ends) {
      context.moveTo(points[i * 2] ?? 0, points[i * 2 + 1] ?? 0);
      for (i++; i < end; i++) context.lineTo(points[i * 2] ?? 0, points[i * 2 + 1] ?? 0);
      context.closePath();
    }
  }

  private place(): void {
    this.context.setTransform(...this.at);
  }

  /** Fills the traced outline. The light is a unit circle that the box places on the face. */
  private light(gradient: CanvasGradient, box: Matrix, base: string | null): void {
    const { context } = this;
    if (base !== null) {
      context.fillStyle = base;
      context.fill();
    }
    context.transform(...box);
    context.fillStyle = gradient;
    context.fill();
    this.place();
  }

  /** The light over everything but the eyes. */
  private sheen(): void {
    const { sheen, sheenBox, edge, edgeBox } = this.paints;
    this.light(sheen, sheenBox, null);
    if (edge !== null) this.light(edge, edgeBox, null);
  }

  private nearer(near: FaceLayer): void {
    const { context, paints } = this;
    if (near.points.length === 0 || near.opacity === 0) return;
    context.globalAlpha = near.opacity * paints.nearShare;
    context.fillStyle = paints.near;
    context.beginPath();
    this.trace(near);
    context.fill();
    context.globalAlpha = 1;
  }

  /** The shadow stays on the ground. It shrinks and fades while the face is in the air. */
  private shadow(lift: number): void {
    const { context, paints } = this;
    const { scale, x: left, y: top } = this.sheet;
    const [y, rx, ry] = paints.groundAt;
    const near = 1 / (1 + lift * 0.22);
    context.setTransform(rx * near * scale, 0, 0, ry * near * scale, 12 * scale + left, y * scale + top);
    context.globalAlpha = near;
    context.fillStyle = paints.ground;
    context.beginPath();
    context.arc(0, 0, 1, 0, 2 * Math.PI);
    context.fill();
    context.globalAlpha = 1;
  }
}

/** Whether a horn or an ear may cover part of an eye. It may say yes too often, never no when one does. */
function covers(front: FaceLayer, eyes: FaceLayer): boolean {
  let first = 0;
  for (const last of eyes.ends) {
    const eye = box(eyes.points, first, last);
    first = last;
    const x = (eye[0] + eye[2]) / 2;
    const y = (eye[1] + eye[3]) / 2;
    let start = 0;
    for (const end of front.ends) {
      const part = box(front.points, start, end);
      if (x > part[0] && x < part[2] && y > part[1] && y < part[3]) return true;
      for (let i = start; i < end; i++) {
        const px = front.points[i * 2] ?? 0;
        const py = front.points[i * 2 + 1] ?? 0;
        if (px > eye[0] && px < eye[2] && py > eye[1] && py < eye[3]) return true;
      }
      start = end;
    }
  }
  return false;
}

/** Left, top, right and bottom of the points from start to end. */
function box(points: Float32Array, start: number, end: number): readonly [number, number, number, number] {
  let x0 = Infinity, y0 = Infinity, x1 = -Infinity, y1 = -Infinity;
  for (let i = start; i < end; i++) {
    const x = points[i * 2] ?? 0;
    const y = points[i * 2 + 1] ?? 0;
    if (x < x0) x0 = x;
    if (x > x1) x1 = x;
    if (y < y0) y0 = y;
    if (y > y1) y1 = y;
  }
  return [x0, y0, x1, y1];
}
