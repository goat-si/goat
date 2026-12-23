import type { FaceFrame, FaceLayerRole } from "../src/engine/types.ts";

export type Contour = readonly (readonly [number, number])[];

export const GRID = 480;

/** Fills contours with the nonzero rule on a grid over the "2 2 20 20" box. */
export function fill(contours: readonly Contour[]): Uint8Array {
  const grid = new Uint8Array(GRID * GRID);
  for (let row = 0; row < GRID; row++) {
    const y = 2 + ((row + 0.5) * 20) / GRID;
    const hits: [number, number][] = [];
    for (const contour of contours) {
      contour.forEach((a, i) => {
        const b = contour[(i + 1) % contour.length]!;
        if (a[1] <= y !== b[1] <= y) hits.push([a[0] + ((b[0] - a[0]) * (y - a[1])) / (b[1] - a[1]), b[1] > a[1] ? 1 : -1]);
      });
    }
    hits.sort((a, b) => a[0] - b[0]);
    let winding = 0;
    hits.forEach(([x, way], i) => {
      winding += way;
      const next = hits[i + 1];
      if (winding === 0 || next === undefined) return;
      const from = Math.max(0, Math.ceil(((x - 2) * GRID) / 20 - 0.5));
      for (let col = from; col < GRID && 2 + ((col + 0.5) * 20) / GRID < next[0]; col++) grid[row * GRID + col] = 1;
    });
  }
  return grid;
}

/** The contours of some layers of a frame, transform applied. */
export function contours(frame: FaceFrame, roles: readonly FaceLayerRole[]): Contour[] {
  const [a, b, c, d, e, f] = frame.transform;
  return frame.layers
    .filter((layer) => roles.includes(layer.role))
    .flatMap((layer) =>
      [...layer.ends].map((end, i) => {
        const start = i === 0 ? 0 : layer.ends[i - 1]!;
        return Array.from({ length: end - start }, (_, j): [number, number] => {
          const x = layer.points[(start + j) * 2]!;
          const y = layer.points[(start + j) * 2 + 1]!;
          return [a * x + c * y + e, b * x + d * y + f];
        });
      }),
    );
}

/** Head without the eyes, as the person sees it. */
export const face = (head: Uint8Array, eyes: Uint8Array): Uint8Array => head.map((on, i) => (on === 1 && eyes[i] === 0 ? 1 : 0));

/** Different pixels as a percentage of the filled ones in the first picture. */
export function difference(a: Uint8Array, b: Uint8Array): number {
  let different = 0;
  let filled = 0;
  a.forEach((on, i) => {
    filled += on;
    if (on !== b[i]) different++;
  });
  return (100 * different) / filled;
}

/** How far a point lies inside a closed contour, in units. Negative outside. */
export function distanceInside(contour: Contour, [x, y]: readonly [number, number]): number {
  let inside = false;
  let near = Infinity;
  contour.forEach((a, i) => {
    const b = contour[(i + 1) % contour.length]!;
    if (a[1] > y !== b[1] > y && x < a[0] + ((b[0] - a[0]) * (y - a[1])) / (b[1] - a[1])) inside = !inside;
    const dx = b[0] - a[0];
    const dy = b[1] - a[1];
    const share = Math.min(1, Math.max(0, ((x - a[0]) * dx + (y - a[1]) * dy) / (dx * dx + dy * dy || 1)));
    near = Math.min(near, Math.hypot(x - a[0] - dx * share, y - a[1] - dy * share));
  });
  return inside ? near : -near;
}
