// The one cursor spec every surface reads (PRD part3/cursor.md 2-1, 3-2 to 3-4, 3-7 and the 6.
// decisions of 2026-11-29). Surfaces draw from these values only; nothing here is per-surface.
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import type { MotionStyle, MotionTiming } from "./motion/index.ts";
import raw from "./cursorSpec.json" with { type: "json" };

interface XY {
  readonly x: number;
  readonly y: number;
}

export interface PhaseLook {
  readonly visible: boolean;
  readonly opacity: number;
}

export interface CursorSpec {
  readonly theme: string;
  readonly arrow: {
    readonly viewBox: XY & { readonly width: number; readonly height: number };
    readonly path: string;
    readonly hotspot: XY;
    readonly sizePx: number;
    readonly fill: string;
    readonly stroke: string;
    readonly strokeWidthPx: number;
    readonly strokeLinejoin: string;
    readonly shadow: string;
  };
  readonly halo: { readonly color: string; readonly radiusPt: number; readonly peakAlpha: number };
  readonly float: {
    readonly periodMs: number;
    readonly swayPt: number;
    readonly bobPt: number;
    readonly tiltDeg: number;
    readonly parkAfterMs: number;
  };
  readonly rotate: { readonly mode: string; readonly maxDeg: number };
  readonly label: {
    readonly mode: string;
    readonly offsetPx: XY;
    readonly heightPx: number;
    readonly radiusPx: number;
    readonly paddingXPx: number;
    readonly background: string;
    readonly color: string;
    readonly fontSizePx: number;
    readonly fontWeight: number;
    readonly stackStepPx: number;
    readonly needsYouDot: { readonly sizePx: number; readonly color: string };
  };
  readonly motion: { readonly style: string; readonly timing: string };
  readonly phases: {
    readonly moving: PhaseLook;
    readonly acting: PhaseLook & {
      readonly holdMs: number;
      readonly ripple: {
        readonly diameterPx: number;
        readonly color: string;
        readonly fromScale: number;
        readonly toScale: number;
        readonly durationMs: number;
        readonly easing: string;
      };
    };
    readonly thinking: PhaseLook & {
      readonly breathe: {
        readonly diameterPx: number;
        readonly color: string;
        readonly opacityFrom: number;
        readonly opacityTo: number;
        readonly scaleFrom: number;
        readonly scaleTo: number;
        readonly periodMs: number;
        readonly iterations: number;
      };
    };
    readonly resting: PhaseLook;
    readonly yielded: PhaseLook;
    readonly hidden: PhaseLook;
  };
  readonly humanInput: {
    readonly browser: PhaseLook & { readonly holdMs: number };
    /** Hidden while a person uses the mouse (v1 `human_input` hide); the host decides when it returns. */
    readonly native: PhaseLook;
  };
  readonly reducedMotion: { readonly fadeMs: number; readonly ripple: boolean; readonly breathe: boolean };
  readonly windowBorder: {
    readonly color: string;
    readonly widthPx: number;
    readonly activeOpacity: number;
    readonly restingOpacity: number;
    readonly needsYouColor: string;
  };
  readonly budget: { readonly mainThreadMsPerFrame: number; readonly fps: number };
}

export const cursorSpec: CursorSpec = raw;

/** The default motion knobs: goat-cu's default style and timing. */
export const cursorMotion = {
  style: raw.motion.style as MotionStyle,
  timing: raw.motion.timing as MotionTiming,
};

/** Where the cursor is drawn: the browser panel and mirrors dim on human input, native overlays hide. */
export type CursorSurface = "browser" | "native";

const KNOWN_PHASES = new Set(["moving", "acting", "thinking", "resting", "yielded", "hidden"]);

/**
 * How a phase looks. An unknown phase from a newer host draws nothing (forward-tolerant enum: a
 * surface never invents a phase). Human input overrides a visible phase per surface.
 */
export function phaseLook(
  phase: AgentCursorPhase,
  options: { readonly surface: CursorSurface; readonly humanInput?: boolean } = { surface: "browser" },
): PhaseLook {
  if (!KNOWN_PHASES.has(phase)) return cursorSpec.phases.hidden;
  const look = cursorSpec.phases[phase as keyof CursorSpec["phases"]];
  if (!look.visible || options.humanInput !== true) return { visible: look.visible, opacity: look.opacity };
  const human = cursorSpec.humanInput[options.surface];
  return { visible: human.visible, opacity: human.opacity };
}
