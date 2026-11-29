// The agent cursor painted onto a 2D canvas: the recording compositor's cursor (PRD part3/cursor.md
// 3-6: "the composited canvas draws the same path"; row 10: one canvas compositor, no in-page
// recording cursor). Replaces the click ring GOAT v1 drew in apps/web/src/browser/
// recordingCompositor.ts:157-185 @ 916b5ccc1b2 (ring 20 px, 600 ms, primaryColor) with the spec
// arrow, ripple and name tag, so a recording shows the cursor the panel shows. v1's redraw rule is
// kept: frames are only needed while something animates (recordingCompositor.ts:142-155).
import { cubicBezier } from "../motion/index.ts";
import { cursorSpec } from "../spec.ts";

const arrow = cursorSpec.arrow;
const ripple = cursorSpec.phases.acting.ripple;
const label = cursorSpec.label;
/** The ripple's curve, read from the same CSS cubic-bezier string the DOM layer animates with. */
const RIPPLE_CURVE = (() => {
  const n = ripple.easing.match(/-?\d+(\.\d+)?/g)?.map(Number) ?? [];
  if (!ripple.easing.startsWith("cubic-bezier(") || n.length !== 4) {
    throw new Error(`cursorSpec ripple easing must be a cubic-bezier(), got ${ripple.easing}`);
  }
  return n as [number, number, number, number];
})();
const VERTICES: readonly (readonly [number, number])[] = (() => {
  const nums = arrow.path.match(/-?\d+(\.\d+)?/g)?.map(Number) ?? [];
  const out: [number, number][] = [];
  for (let i = 0; i + 1 < nums.length; i += 2) out.push([nums[i]!, nums[i + 1]!]);
  return out;
})();

export interface CanvasCursorFrame {
  /** Hotspot in canvas pixels. */
  readonly x: number;
  readonly y: number;
  /** Canvas pixels per CSS pixel (display scale times zoom). */
  readonly scale: number;
  /** The phase opacity (see phaseLook). */
  readonly opacity: number;
  /** Lean in radians (see leanAt); 0 upright. */
  readonly rotation?: number;
  /** Milliseconds since the acting report, while the ripple plays. */
  readonly rippleAgeMs?: number | null;
  readonly label?: string | null;
  readonly needsYou?: boolean;
  /** This tag's place among the tags drawn at once; each further tag sits one stackStepPx lower (PRD 3-3). */
  readonly labelStackIndex?: number;
}

/** The ripple's eased progress 0..1 (same curve as the DOM layer), or null once it has ended. */
export function rippleProgress(ageMs: number | null | undefined): number | null {
  if (ageMs === null || ageMs === undefined || ageMs < 0 || ageMs >= ripple.durationMs) return null;
  return cubicBezier(...RIPPLE_CURVE, ageMs / ripple.durationMs);
}

/**
 * Paints the cursor and returns the milliseconds until the next frame is needed, or null when the
 * picture will not change by itself (v1 nextRedraw: nothing redraws at rest).
 */
export function paintAgentCursor(context: CanvasRenderingContext2D, frame: CanvasCursorFrame): number | null {
  const { x, y, scale, opacity } = frame;
  if (opacity <= 0) return null;
  context.save();
  context.globalAlpha = opacity;
  context.translate(x, y);

  const progress = rippleProgress(frame.rippleAgeMs);
  if (progress !== null) {
    const radius = ((ripple.diameterPx / 2) * (ripple.fromScale + (ripple.toScale - ripple.fromScale) * progress)) * scale;
    context.save();
    context.globalAlpha = opacity * (1 - progress);
    context.fillStyle = ripple.color;
    context.beginPath();
    context.arc(0, 0, radius, 0, Math.PI * 2);
    context.fill();
    context.restore();
  }

  context.save();
  context.rotate(frame.rotation ?? 0);
  const unit = (arrow.sizePx / arrow.viewBox.width) * scale;
  context.scale(unit, unit);
  context.translate(-arrow.hotspot.x, -arrow.hotspot.y);
  context.shadowColor = "rgba(0,0,0,0.30)";
  context.shadowBlur = 2 * scale;
  context.shadowOffsetY = 1 * scale;
  context.beginPath();
  VERTICES.forEach(([vx, vy], i) => (i === 0 ? context.moveTo(vx, vy) : context.lineTo(vx, vy)));
  context.closePath();
  context.fillStyle = arrow.fill;
  context.fill();
  context.shadowColor = "transparent";
  context.lineJoin = "round";
  context.lineWidth = arrow.strokeWidthPx / (arrow.sizePx / arrow.viewBox.width);
  context.strokeStyle = arrow.stroke;
  context.stroke();
  context.restore();

  if (frame.label) {
    context.save();
    context.font = `${label.fontWeight} ${label.fontSizePx * scale}px system-ui, sans-serif`;
    const dot = frame.needsYou ? label.needsYouDot.sizePx * scale : 0;
    const gap = frame.needsYou ? 4 * scale : 0;
    const textWidth = context.measureText(frame.label).width;
    const width = textWidth + dot + gap + 2 * label.paddingXPx * scale;
    const height = label.heightPx * scale;
    const left = label.offsetPx.x * scale;
    const top = (label.offsetPx.y + (frame.labelStackIndex ?? 0) * label.stackStepPx) * scale;
    context.fillStyle = label.background;
    context.beginPath();
    context.roundRect(left, top, width, height, label.radiusPx * scale);
    context.fill();
    let cursorX = left + label.paddingXPx * scale;
    if (frame.needsYou) {
      context.fillStyle = label.needsYouDot.color;
      context.beginPath();
      context.arc(cursorX + dot / 2, top + height / 2, dot / 2, 0, Math.PI * 2);
      context.fill();
      cursorX += dot + gap;
    }
    context.fillStyle = label.color;
    context.textBaseline = "middle";
    context.fillText(frame.label, cursorX, top + height / 2);
    context.restore();
  }

  context.restore();
  return progress !== null ? Math.min(1000 / cursorSpec.budget.fps, ripple.durationMs - (frame.rippleAgeMs ?? 0)) : null;
}
