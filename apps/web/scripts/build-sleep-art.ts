// Writes src/face/sleepArt.gen.ts: the engine's rest picture of a sleeping face as numbers for the still SVG, so a page
// of still faces shows the same picture without loading the engine. src/face/sleepArt.test.ts fails when it is stale.
//
//   node apps/web/scripts/build-sleep-art.ts
import { writeFileSync } from "node:fs";
import { fileURLToPath } from "node:url";
import { createFaceEngine, FACE_RIG, type FaceFrame, type FaceLayerRole, type FaceRigId } from "@goat2/bot-face/engine";

export const SLEEP_ART_PATH = fileURLToPath(new URL("../src/face/sleepArt.gen.ts", import.meta.url));

type Point = readonly [number, number];
type Matrix = readonly [number, number, number, number, number, number];

/** GOAT's horns and ears lose no more than this many face units. */
const TOLERANCE = 0.015;
/** How far a lid drawn by a matrix may be from the engine's, in face units. */
const LID_TOLERANCE = 0.06;

/** The value, or an error where the engine's data is not what this script expects. */
function sure<T>(value: T | null | undefined): T {
  if (value === null || value === undefined) throw new Error("the engine's rest picture has an unexpected form");
  return value;
}

const short = (value: number, digits: number): string => String(Number(value.toFixed(digits)) || 0);
const matrixText = (m: Matrix): string => m.map((value, i) => short(value, i < 4 ? 4 : 3)).join(" ");

function contours(frame: FaceFrame, role: FaceLayerRole): Point[][] {
  const layer = sure(frame.layers.find((each) => each.role === role));
  let start = 0;
  return [...layer.ends].map((end) => {
    const out: Point[] = [];
    for (; start < end; start++) out.push([sure(layer.points[start * 2]), sure(layer.points[start * 2 + 1])]);
    return out;
  });
}

/** The affine map that brings from closest to to, by least squares around the middles. */
function fit(from: readonly Point[], to: readonly Point[]): Matrix {
  const middle = (points: readonly Point[], axis: 0 | 1) => points.reduce((sum, point) => sum + point[axis], 0) / points.length;
  const [fx, fy, tx, ty] = [middle(from, 0), middle(from, 1), middle(to, 0), middle(to, 1)];
  let xx = 0, xy = 0, yy = 0, ax = 0, ay = 0, bx = 0, by = 0;
  from.forEach(([px, py], i) => {
    const goal = sure(to[i]);
    const x = px - fx;
    const y = py - fy;
    const u = goal[0] - tx;
    const v = goal[1] - ty;
    xx += x * x;
    xy += x * y;
    yy += y * y;
    ax += x * u;
    ay += y * u;
    bx += x * v;
    by += y * v;
  });
  const det = xx * yy - xy * xy;
  const a = (ax * yy - ay * xy) / det;
  const c = (ay * xx - ax * xy) / det;
  const b = (bx * yy - by * xy) / det;
  const d = (by * xx - bx * xy) / det;
  return [a, b, c, d, tx - a * fx - c * fy, ty - b * fx - d * fy];
}

/** Leaves out the points of a closed line that change it by less than the tolerance. */
function simplify(points: readonly Point[]): Point[] {
  const keep = (part: readonly Point[]): Point[] => {
    const a = sure(part[0]);
    const b = sure(part.at(-1));
    const length = Math.hypot(b[0] - a[0], b[1] - a[1]);
    let far = 0;
    let at = 0;
    for (let i = 1; i < part.length - 1; i++) {
      const [x, y] = sure(part[i]);
      const off = length === 0 ? Math.hypot(x - a[0], y - a[1]) : Math.abs((b[0] - a[0]) * (a[1] - y) - (a[0] - x) * (b[1] - a[1])) / length;
      if (off > far) [far, at] = [off, i];
    }
    return far > TOLERANCE ? [...keep(part.slice(0, at + 1)).slice(0, -1), ...keep(part.slice(at))] : [a, b];
  };
  return keep([...points, sure(points[0])]).slice(0, -1);
}

const flat = (points: readonly number[], scale: number): Point[] =>
  Array.from({ length: points.length / 2 }, (_, i) => [sure(points[i * 2]) * scale, sure(points[i * 2 + 1]) * scale]);

const pointsText = (points: readonly Point[]): string => simplify(points).flatMap((point) => point.map((value) => short(value, 2))).join(" ");

/**
 * Where the engine puts the two lids, as matrices. The art's own scale goes into the matrix, so both bots share one
 * drawing. A lid that bends more than a matrix can follow is written as the outline the engine draws.
 */
const lids = (frame: FaceFrame, art: readonly number[], scale: number): string[] =>
  contours(frame, "eyes").map((eye) => {
    const from = flat(art, 1 / scale);
    const to = alignTo(from, eye);
    const [a, b, c, d, e, f] = fit(from, to);
    const off = Math.max(...from.map(([x, y], i) => {
      const [toX, toY] = sure(to[i]);
      return Math.hypot(a * x + c * y + e - toX, b * x + d * y + f - toY);
    }));
    return off > LID_TOLERANCE ? `M${pointsText(eye)}Z` : matrixText([a, b, c, d, e, f]);
  });

/** The engine closes contours clockwise and may start them elsewhere: brings both lines into step. */
function alignTo(from: readonly Point[], to: readonly Point[]): Point[] {
  const middle = (points: readonly Point[], axis: 0 | 1) => points.reduce((sum, point) => sum + point[axis], 0) / points.length;
  const dx = middle(to, 0) - middle(from, 0);
  const dy = middle(to, 1) - middle(from, 1);
  const count = to.length;
  let best: Point[] = [...to];
  let least = Infinity;
  for (const way of [1, -1]) {
    for (let shift = 0; shift < count; shift++) {
      const turned = to.map((_, i) => sure(to[(((shift + way * i) % count) + count) % count]));
      const off = from.reduce((sum, point, i) => {
        const [x, y] = sure(turned[i]);
        return sum + (point[0] + dx - x) ** 2 + (point[1] + dy - y) ** 2;
      }, 0);
      if (off < least) [least, best] = [off, turned];
    }
  }
  return best;
}

export function sleepArtText(): string {
  const rest = (rig: FaceRigId) => {
    const frame = createFaceEngine({ rig, seed: "sleep", sizePx: 100, state: "sleeping" }).rest();
    return { frame, head: matrixText(frame.transform) };
  };
  const goat = rest("goat");
  // The right half mirrors the left one, so only the left one is written.
  const parts = [...contours(goat.frame, "back"), ...contours(goat.frame, "front")].filter(
    (part) => part.reduce((sum, point) => sum + point[0], 0) / part.length < 12,
  );
  const heights = sure(contours(goat.frame, "body")[0]).map((point) => point[1]);
  const high = short((Math.max(...heights) - Math.min(...heights)) / 2, 3);
  const { centre, radii } = FACE_RIG.goat;
  const wide = radii[0];
  return (
    [
      "// Generated by scripts/build-sleep-art.ts from the engine's rest picture. Do not edit.",
      "/** SVG matrices by shape: [head, left lid, right lid, body]. A lid that starts with M is an outline. */",
      "export const MEMBER_SLEEP = {",
      ...(Object.keys(FACE_RIG.member.shapes) as (keyof typeof FACE_RIG.member.shapes)[]).map((shape) => {
        const { frame, head } = rest(shape);
        const member = FACE_RIG.member.shapes[shape];
        const awake = member.outline.map((reach, i): Point => {
          const angle = (2 * Math.PI * i) / member.outline.length;
          return [member.centre[0] + reach * Math.cos(angle), member.centre[1] + reach * Math.sin(angle)];
        });
        const body = fit(awake, alignTo(awake, sure(contours(frame, "body")[0])));
        return "  " + shape + ": " + JSON.stringify([head, ...lids(frame, sure(FACE_RIG.memberArt.sleeping).left.points, 0.89), matrixText(body)]) + ",";
      }),
      "} as const;",
      "/** [head, left lid, right lid]. */",
      "export const GOAT_SLEEP = " + JSON.stringify([goat.head, ...lids(goat.frame, FACE_RIG.art.sleeping.left.points, 1)]) + " as const;",
      "export const GOAT_SLEEP_DOME = " + JSON.stringify(`M${centre[0] - wide} ${centre[1]}a${wide} ${high} 0 0 1 ${2 * wide} 0a${wide} ${high} 0 0 1 ${-2 * wide} 0Z`) + ";",
      "/** Outlines of GOAT's left ear and horn. The right ones mirror them at x 12. */",
      "export const GOAT_SLEEP_LEFT = [",
      ...parts.map((part) => "  " + JSON.stringify(pointsText(part)) + ","),
      "] as const;",
    ].join("\n") + "\n"
  );
}

if (process.argv[1] === fileURLToPath(import.meta.url)) writeFileSync(SLEEP_ART_PATH, sleepArtText());
