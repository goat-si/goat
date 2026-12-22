// What a screenshot paints when the page moved a little between two verifications of its masks (CaptureRedaction.ts).
// The pixels are taken between them, so each sensitive box is painted over everywhere it was: the union of the box in
// both verifications and of every position the page measured in between (captureRedactionPage.ts sweptRects). The boxes
// inside an iframe that moved are padded by the furthest it was from where it is now. Anything larger or different in
// kind (a box moved past the cap, appeared or disappeared, the viewport or its scale changed) has no safe union: null,
// and the capture is refused.
import type { FrameVerification, RedactionRect } from "./captureRedactionTypes.ts";

/** How far an edge of a sensitive box may move, in CSS pixels. captureRedactionPage.ts repeats it (it runs in the page). */
export const MAX_REDACTION_DRIFT_PX = 64;

export interface FrameGeometry {
  /** The boxes as last verified. */
  readonly rects: ReadonlyArray<RedactionRect>;
  readonly childFrameRects: Readonly<Record<string, RedactionRect>>;
  readonly dpr: number | undefined;
  readonly viewportWidth: number | undefined;
  readonly viewportHeight: number | undefined;
}

export interface DriftedGeometry {
  /** The boxes to paint, in the frame's viewport. */
  readonly paintRects: ReadonlyArray<RedactionRect>;
  /** How far each child iframe was from its last box. */
  readonly childFramePad: Readonly<Record<string, number>>;
}

const edgeDrift = (a: RedactionRect, b: RedactionRect): number =>
  Math.max(
    Math.abs(a.x - b.x),
    Math.abs(a.y - b.y),
    Math.abs(a.x + a.width - b.x - b.width),
    Math.abs(a.y + a.height - b.y - b.height),
  );

const unionRect = (a: RedactionRect, b: RedactionRect): RedactionRect => {
  const x = Math.min(a.x, b.x);
  const y = Math.min(a.y, b.y);
  return { x, y, width: Math.max(a.x + a.width, b.x + b.width) - x, height: Math.max(a.y + a.height, b.y + b.height) - y };
};

const moved = (before: number | undefined, after: number | undefined, tolerance: number): boolean =>
  before !== undefined && after !== undefined && Math.abs(before - after) > tolerance;

export const mergeDriftedGeometry = (previous: FrameGeometry, next: FrameVerification): DriftedGeometry | null => {
  const rects = next.rects ?? [];
  const childFrameRects = next.childFrameRects ?? previous.childFrameRects;
  if (
    moved(previous.dpr, next.dpr, 0.01) ||
    moved(previous.viewportWidth, next.viewportWidth, 0.5) ||
    moved(previous.viewportHeight, next.viewportHeight, 0.5) ||
    rects.length !== previous.rects.length ||
    (next.sweptRects !== undefined && next.sweptRects.length !== rects.length) ||
    Object.keys(childFrameRects).length !== Object.keys(previous.childFrameRects).length
  )
    return null;
  const paintRects: RedactionRect[] = [];
  for (const [index, rect] of rects.entries()) {
    const before = previous.rects[index];
    // Written so that a NaN refuses too.
    if (before === undefined || !(edgeDrift(before, rect) <= MAX_REDACTION_DRIFT_PX)) return null;
    paintRects.push(unionRect(unionRect(before, rect), next.sweptRects?.[index] ?? rect));
  }
  const childFramePad: Record<string, number> = {};
  for (const [frameId, rect] of Object.entries(childFrameRects)) {
    const before = previous.childFrameRects[frameId];
    if (before === undefined || !(edgeDrift(before, rect) <= MAX_REDACTION_DRIFT_PX)) return null;
    childFramePad[frameId] = Math.max(edgeDrift(before, rect), next.childFrameDrift?.[frameId] ?? 0);
  }
  return { paintRects, childFramePad };
};
