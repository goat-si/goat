// The agent cursor painted onto a 2D canvas for the recording compositor: the same cursor the DOM layer draws, from the
// same cursorSpec.json (GOAT 1's helper arrow, Overlay.swift:132-147 @ 916b5ccc1b2; the click ring of v1
// apps/web/src/browser/recordingCompositor.ts:157-183, ring 20 px growing by half over 600 ms; GOAT 2's native name
// pill). v1's redraw rule is kept: frames are only needed while something animates (recordingCompositor.ts:142-155).
import { cursorSpec } from "../spec.ts";

const arrow = cursorSpec.arrow;
const ripple = cursorSpec.ripple;
const label = cursorSpec.label;

export interface CanvasCursorFrame {
  /** Tip in canvas pixels. */
  readonly x: number;
  readonly y: number;
  /** Canvas pixels per CSS pixel (display scale times zoom). */
  readonly scale: number;
  /** The phase opacity (see phaseLook). */
  readonly opacity: number;
  /** Milliseconds since the click report, while the ring plays. */
  readonly rippleAgeMs?: number | null;
  readonly label?: string | null;
  readonly needsYou?: boolean;
  /** This pill's place among the pills drawn at once; each further pill sits one stackStepPx lower. */
  readonly labelStackIndex?: number;
}

/** The click ring's progress 0..1 (linear, as v1's), or null once it has ended. */
export function rippleProgress(ageMs: number | null | undefined): number | null {
  if (ageMs === null || ageMs === undefined || ageMs < 0 || ageMs >= ripple.durationMs) return null;
  return ageMs / ripple.durationMs;
}

/**
 * Paints the click ring centred on (x, y) at the given canvas scale: the agent's click and, in a recording, a person's
 * press (v1 drew its ring for presses). Returns false once the ring has ended.
 */
export function paintClickRing(
  context: CanvasRenderingContext2D,
  ring: { readonly x: number; readonly y: number; readonly scale: number; readonly ageMs: number | null; readonly color?: string },
): boolean {
  const progress = rippleProgress(ring.ageMs);
  if (progress === null) return false;
  const color = ring.color ?? arrow.fill;
  const base = typeof context.globalAlpha === "number" ? context.globalAlpha : 1;
  const opacity = ripple.fromOpacity * (1 - progress);
  context.save();
  context.strokeStyle = color;
  context.fillStyle = color;
  context.lineWidth = ripple.strokeWidthPx * ring.scale;
  context.beginPath();
  context.arc(ring.x, ring.y, ripple.radiusPx * ring.scale * (1 + progress * (ripple.toScale - 1)), 0, Math.PI * 2);
  context.globalAlpha = base * opacity * ripple.fillAlpha;
  context.fill();
  context.globalAlpha = base * opacity;
  context.stroke();
  context.restore();
  return true;
}

/** Shortens text with an ellipsis until it fits in maxWidth (the helper's truncationMode .end). */
function fitText(context: CanvasRenderingContext2D, text: string, maxWidth: number): string {
  if (context.measureText(text).width <= maxWidth) return text;
  let shown = text;
  while (shown.length > 1 && context.measureText(`${shown}…`).width > maxWidth) shown = shown.slice(0, -1);
  return `${shown}…`;
}

/**
 * Paints the cursor and returns the milliseconds until the next frame is needed, or null when the
 * picture will not change by itself (v1 nextRedraw: nothing redraws at rest).
 */
export function paintAgentCursor(context: CanvasRenderingContext2D, frame: CanvasCursorFrame): number | null {
  const { x, y, scale, opacity } = frame;
  if (opacity <= 0) return null;
  const accent = frame.needsYou ? arrow.needsYouFill : arrow.fill;
  context.save();
  context.globalAlpha = opacity;
  context.translate(x, y);

  const rippling = paintClickRing(context, { x: 0, y: 0, scale, ageMs: frame.rippleAgeMs ?? null, color: accent });

  context.save();
  context.scale(scale, scale);
  context.shadowColor = arrow.shadow.color;
  context.shadowBlur = arrow.shadow.blurPx * scale;
  context.shadowOffsetX = arrow.shadow.offsetXPx * scale;
  context.shadowOffsetY = arrow.shadow.offsetYPx * scale;
  context.beginPath();
  arrow.points.forEach(([px = 0, py = 0], i) => (i === 0 ? context.moveTo(px, py) : context.lineTo(px, py)));
  context.closePath();
  context.fillStyle = accent;
  context.fill();
  context.shadowColor = "transparent";
  context.lineJoin = arrow.strokeLinejoin as CanvasLineJoin;
  context.lineWidth = arrow.strokeWidthPx;
  context.strokeStyle = arrow.stroke;
  context.stroke();
  context.restore();

  if (frame.label) {
    context.save();
    context.font = `${label.fontWeight} ${label.fontSizePx * scale}px system-ui, -apple-system, sans-serif`;
    const padding = label.paddingXPx * scale;
    const text = fitText(context, frame.label, label.maxWidthPx * scale - 2 * padding);
    const width = Math.min(label.maxWidthPx * scale, Math.max(label.minWidthPx * scale, context.measureText(text).width + 2 * padding));
    const height = label.heightPx * scale;
    const left = label.offsetPx.x * scale;
    const top = (label.offsetPx.y + (frame.labelStackIndex ?? 0) * label.stackStepPx) * scale;
    context.fillStyle = frame.needsYou ? label.needsYouBackground : label.background;
    context.beginPath();
    context.roundRect(left, top, width, height, label.radiusPx * scale);
    context.fill();
    context.lineWidth = label.borderWidthPx * scale;
    context.strokeStyle = label.border;
    context.stroke();
    context.fillStyle = label.color;
    context.textAlign = "center";
    context.textBaseline = "middle";
    context.fillText(text, left + width / 2, top + height / 2);
    context.restore();
  }

  context.restore();
  return rippling ? Math.min(1000 / cursorSpec.budget.fps, ripple.durationMs - (frame.rippleAgeMs ?? 0)) : null;
}
