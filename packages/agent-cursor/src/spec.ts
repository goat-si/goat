// The one cursor every TS surface draws: GOAT 1's agent cursor at 916b5ccc1b2 (lane doc
// docs/lanes/goat2_ts_p3_cursor_parity.md lists every value and where it comes from). The shape, colour, glide,
// retarget, think ring and window border are the macOS helper's (apps/desktop/native/computer-use-helper/
// Overlay.swift:24-31,132-154,200,256-306), so the browser panel, the app picture card and GOAT 2's native overlay
// (which draws the same helper arrow) show one cursor. The dims are the web mark's
// (apps/web/src/components/preview/agentBrowserCursorLogic.ts:3-6), the click ring is the recording compositor's
// (apps/web/src/browser/recordingCompositor.ts:157-183), the name pill is GOAT 2's native pill (Overlay.swift
// updateCursorLabel). Surfaces draw from these values only; nothing here is per-surface.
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
    /** The outline from the tip (0, 0), x right and y down, in CSS px. */
    readonly points: readonly (readonly number[])[];
    readonly widthPx: number;
    readonly heightPx: number;
    readonly fill: string;
    readonly needsYouFill: string;
    readonly stroke: string;
    readonly strokeWidthPx: number;
    readonly strokeLinejoin: string;
    readonly shadow: { readonly color: string; readonly offsetXPx: number; readonly offsetYPx: number; readonly blurPx: number };
  };
  readonly think: {
    readonly diameterPx: number;
    readonly strokeWidthPx: number;
    readonly strokeAlpha: number;
    readonly opacityFrom: number;
    readonly opacityTo: number;
    /** One there-and-back pulse (the helper's 0.6 s autoreversed). */
    readonly periodMs: number;
    readonly iterations: number;
  };
  readonly ripple: {
    readonly radiusPx: number;
    readonly toScale: number;
    readonly durationMs: number;
    readonly strokeWidthPx: number;
    readonly fillAlpha: number;
    readonly fromOpacity: number;
  };
  readonly label: {
    readonly offsetPx: XY;
    readonly heightPx: number;
    readonly minWidthPx: number;
    readonly maxWidthPx: number;
    readonly paddingXPx: number;
    readonly radiusPx: number;
    readonly background: string;
    readonly needsYouBackground: string;
    readonly border: string;
    readonly borderWidthPx: number;
    readonly shadow: string;
    readonly color: string;
    readonly fontSizePx: number;
    readonly fontWeight: number;
    readonly stackStepPx: number;
  };
  readonly motion: {
    readonly minGlidePx: number;
    readonly glideBaseMs: number;
    readonly glidePerBitMs: number;
    readonly glideTargetWidthPx: number;
    readonly glideMinMs: number;
    readonly glideMaxMs: number;
    readonly keyframeSteps: number;
    readonly retargetOmega: number;
    readonly retargetMs: number;
    /** Phases whose move glides; any other phase's move jumps (Overlay.swift:200). */
    readonly glidePhases: readonly string[];
  };
  readonly phases: {
    readonly moving: PhaseLook;
    readonly acting: PhaseLook;
    readonly thinking: PhaseLook;
    readonly resting: PhaseLook;
    readonly yielded: PhaseLook;
    readonly hidden: PhaseLook;
  };
  readonly humanInput: {
    readonly browser: PhaseLook & { readonly holdMs: number };
    /** Hidden while a person uses the mouse (v1 `human_input` hide); the host decides when it returns. */
    readonly native: PhaseLook;
  };
  readonly reducedMotion: { readonly fadeFromOpacity: number; readonly fadeMs: number };
  readonly windowBorder: {
    readonly color: string;
    readonly needsYouColor: string;
    readonly idleWidthPx: number;
    readonly activeWidthPx: number;
    readonly idleOpacity: number;
    readonly activeOpacity: number;
  };
  readonly budget: { readonly mainThreadMsPerFrame: number; readonly fps: number };
}

export const cursorSpec: CursorSpec = raw;

/** The goat-cu motion knobs, for planSnapshotMove callers; no surface draws with them any more. */
export const cursorMotion = {
  style: "signature_arc" as MotionStyle,
  timing: "steady" as MotionTiming,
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

/** "#RRGGBB" at an alpha, as rgba() (the helper's withAlphaComponent). */
export function withAlpha(hex: string, alpha: number): string {
  const n = Number.parseInt(hex.slice(1), 16);
  return `rgba(${(n >> 16) & 255}, ${(n >> 8) & 255}, ${n & 255}, ${alpha})`;
}

/** The arrow outline as an SVG path ("M0 0 L0 22 L6 16 L15 17 Z"). */
export const arrowPath = (): string =>
  `${cursorSpec.arrow.points.map(([x, y], i) => `${i === 0 ? "M" : "L"}${x} ${y}`).join(" ")} Z`;

/** The window border for a phase (GOAT 2 native OverlayBorderStyle.resolve, v1 Overlay.swift:28-31). */
export function windowBorderLook(phase: AgentCursorPhase, needsYou: boolean) {
  const b = cursorSpec.windowBorder;
  const acting = phase === "acting" || phase === "moving";
  return {
    color: needsYou ? b.needsYouColor : b.color,
    widthPx: acting ? b.activeWidthPx : b.idleWidthPx,
    opacity: acting ? b.activeOpacity : b.idleOpacity,
  };
}
