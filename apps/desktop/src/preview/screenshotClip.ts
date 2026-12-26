import type { EmulatedViewport } from "../screen/ScreenTabEmulate.ts";

export interface CaptureClip {
  readonly x: number;
  readonly y: number;
  readonly width: number;
  readonly height: number;
  readonly scale: number;
}

interface LayoutMetrics {
  readonly cssContentSize?: { width: number; height: number; x: number; y: number };
  readonly cssVisualViewport?: { pageX: number; pageY: number; offsetX?: number; offsetY?: number; scale: number };
}

// Use page coordinates on the redacted CDP surface. A guest's compositor bounds
// can be smaller than an emulated desktop or wider than an emulated phone.
export function screenshotClip(raw: unknown, viewport: EmulatedViewport | undefined, fullPage: boolean): CaptureClip {
  const metrics = raw as LayoutMetrics | null;
  const visual = metrics?.cssVisualViewport;
  if (!visual || !Number.isFinite(visual.scale) || visual.scale <= 0 || !Number.isFinite(visual.pageX) ||
      !Number.isFinite(visual.pageY) || visual.offsetX || visual.offsetY) {
    throw new Error("Cannot verify screenshot viewport");
  }
  if (fullPage) {
    const doc = metrics?.cssContentSize;
    if (!doc || doc.x !== 0 || doc.y !== 0 || visual.pageX !== 0 || visual.pageY !== 0 ||
        !Number.isFinite(doc.width) || !Number.isFinite(doc.height) || doc.width <= 0 || doc.height <= 0) {
      throw new Error("Full-page capture requires a document at its origin");
    }
    return { x: 0, y: 0, width: Math.ceil(doc.width), height: Math.ceil(doc.height), scale: 1 };
  }
  if (!viewport) throw new Error("Missing screenshot viewport");
  const scale = visual.scale;
  return { x: visual.pageX, y: visual.pageY, width: viewport.width / scale, height: viewport.height / scale, scale };
}
