import type { GoatBotFaceState } from "@goat2/client-runtime/goatBot";
import { VELVET_SPHERE_MATERIAL } from "../../lib/mobileTheme";

/**
 * Single continuous closed silhouette contour merging head dome, left/right ears, and left/right
 * horns on `viewBox="2 2 20 20"` with 0px outer stroke (docs/MOTION.md §1.2).
 * `GOAT_BOT_HEAD_PATH` from `@goat2/client-runtime/goatBot` remains used for `<= 20px` surfaces.
 */
export const GOAT_BOT_UNIFIED_CONTOUR = [
  "M 10.8 6.1",
  "C 11.5 5.95 12.5 5.95 13.2 6.1",
  "C 13.6 5.1 14.3 4.2 15.0 3.6",
  "C 15.65 4.65 15.85 6.0 15.72 7.25",
  "C 16.55 7.22 17.35 7.42 18.05 7.75",
  "C 19.15 8.25 20.3 9.1 20.9 10.05",
  "C 21.25 10.65 21.45 11.4 21.25 11.9",
  "C 21.05 12.4 20.5 12.55 20.0 12.4",
  "C 19.25 12.15 18.55 11.5 18.08 10.85",
  "C 18.36 11.52 18.5 12.25 18.5 13.0",
  "C 18.5 16.92 15.59 20.1 12.0 20.1",
  "C 8.41 20.1 5.5 16.92 5.5 13.0",
  "C 5.5 12.25 5.64 11.52 5.92 10.85",
  "C 5.45 11.5 4.75 12.15 4.0 12.4",
  "C 3.5 12.55 2.95 12.4 2.75 11.9",
  "C 2.55 11.4 2.75 10.65 3.1 10.05",
  "C 3.7 9.1 4.85 8.25 5.95 7.75",
  "C 6.65 7.42 7.45 7.22 8.28 7.25",
  "C 8.15 6.0 8.35 4.65 9.0 3.6",
  "C 9.7 4.2 10.4 5.1 10.8 6.1",
  "Z",
].join(" ");

export const GOAT_BOT_3D_MATERIAL = VELVET_SPHERE_MATERIAL;

/** Resting eye centers on the shared 20-unit `2 2 20 20` viewBox. */
export const GOAT_BOT_EYE_LEFT_X = 8.9;
export const GOAT_BOT_EYE_RIGHT_X = 15.1;
export const GOAT_BOT_EYE_Y = 12.4;
export const GOAT_BOT_EYE_LEFT_ORIGIN = "34.5% 52%";
export const GOAT_BOT_EYE_RIGHT_ORIGIN = "65.5% 52%";

/** Locked Grok-style unit-sphere projection geometry (docs/MOTION.md §2.1). */
export const GOAT_BOT_EYE_BASE_LONGITUDE_DEG = 26;
const BASE_LONGITUDE_RAD = (GOAT_BOT_EYE_BASE_LONGITUDE_DEG * Math.PI) / 180;
const HALF_EYE_SEPARATION = (GOAT_BOT_EYE_RIGHT_X - GOAT_BOT_EYE_LEFT_X) / 2; // 3.1
export const GOAT_BOT_EYE_SPHERE_RADIUS = HALF_EYE_SEPARATION / Math.sin(BASE_LONGITUDE_RAD);
const FACE_UNITS = 20;
const REFERENCE_MOTION_X = 0.85;
const TARGET_PEAK_YAW_DEG = 24;
const MAX_YAW_DEG = 26;

export interface SphericalEyeProjection {
  readonly translateX: number;
  readonly scaleX: number;
}

/**
 * Projects a horizontal gaze frame (`frame.x` from `botFaceMotion.ts`) onto the locked unit sphere
 * (`λ₀ = 26°`, `R = 3.1 / sin(26°) ≈ 7.07`) for an independent left (`side = -1`) or right
 * (`side = 1`) eye layer:
 * - `Δx_i = R · (sin(λ_i0 + Δψ) - sin(λ_i0))`
 * - `scaleX_i = cos(λ_i0 + Δψ) / cos(λ₀)`
 */
export function projectSphericalEyeFrame(
  frameX: number,
  side: -1 | 1,
  size: number,
): SphericalEyeProjection {
  if (frameX === 0) {
    return { translateX: 0, scaleX: 1 };
  }
  const yawDeg = Math.max(
    -MAX_YAW_DEG,
    Math.min(MAX_YAW_DEG, (frameX / REFERENCE_MOTION_X) * TARGET_PEAK_YAW_DEG),
  );
  const yawRad = (yawDeg * Math.PI) / 180;
  const baseLongitude = side * BASE_LONGITUDE_RAD;
  const shiftedLongitude = baseLongitude + yawRad;
  const deltaSvgX =
    GOAT_BOT_EYE_SPHERE_RADIUS * (Math.sin(shiftedLongitude) - Math.sin(baseLongitude));
  const scaleX = Math.cos(shiftedLongitude) / Math.cos(BASE_LONGITUDE_RAD);
  return {
    translateX: (deltaSvgX * size) / FACE_UNITS,
    scaleX,
  };
}

export interface SingleEyeArt {
  readonly eyes: string;
  readonly strokes: string;
}

export interface SplitGoatBotHeadArt {
  readonly left: SingleEyeArt;
  readonly right: SingleEyeArt;
  readonly sleepMark: boolean;
  readonly accent?: string | undefined;
  readonly eyesOpacity?: number | undefined;
}

const HALF_WIDTH = 0.9;
const HALF_HEIGHT = 1.85;
const LEAN = 6;
const n = (value: number) => Number(value.toFixed(3));

function capsule(x: number, y: number, halfWidth: number, halfHeight: number, tilt: number) {
  const angle = (tilt * Math.PI) / 180;
  const up = { x: Math.sin(angle), y: -Math.cos(angle) };
  const side = { x: Math.cos(angle), y: Math.sin(angle) };
  const reach = Math.max(0, halfHeight - halfWidth);
  const top = { x: x + up.x * reach, y: y + up.y * reach };
  const bottom = { x: x - up.x * reach, y: y - up.y * reach };
  const r = halfWidth;
  return (
    "M" +
    n(top.x - side.x * r) +
    " " +
    n(top.y - side.y * r) +
    " A" +
    r +
    " " +
    r +
    " 0 0 1 " +
    n(top.x + side.x * r) +
    " " +
    n(top.y + side.y * r) +
    " L" +
    n(bottom.x + side.x * r) +
    " " +
    n(bottom.y + side.y * r) +
    " A" +
    r +
    " " +
    r +
    " 0 0 1 " +
    n(bottom.x - side.x * r) +
    " " +
    n(bottom.y - side.y * r) +
    " Z"
  );
}

/** Half-lidded eye (flat upper lid, rounded lower bowl, 0.42× idle height = 1.554u) for connecting handshake. */
function halfLid(x: number, y: number, halfWidth: number, lidHeight: number): string {
  const top = y - lidHeight * 0.32;
  const rx = halfWidth;
  const ry = Math.max(0.25, lidHeight);
  return (
    "M" +
    n(x - rx) +
    " " +
    n(top) +
    " L" +
    n(x + rx) +
    " " +
    n(top) +
    " A" +
    n(rx) +
    " " +
    n(ry) +
    " 0 0 1 " +
    n(x - rx) +
    " " +
    n(top) +
    " Z"
  );
}

function arc(x: number, y: number, halfSpan: number, bend: number): string {
  return (
    "M" +
    n(x - halfSpan) +
    " " +
    n(y) +
    " Q" +
    n(x) +
    " " +
    n(y + bend) +
    " " +
    n(x + halfSpan) +
    " " +
    n(y)
  );
}

const SPLIT_HEAD_ART: Record<GoatBotFaceState, SplitGoatBotHeadArt> = {
  idle: {
    left: { eyes: capsule(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y, HALF_WIDTH, HALF_HEIGHT, LEAN), strokes: "" },
    right: { eyes: capsule(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), strokes: "" },
    sleepMark: false,
  },
  reading: {
    left: { eyes: capsule(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y + 0.7, 0.81, 1.48, LEAN), strokes: "" },
    right: { eyes: capsule(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y + 0.7, 0.81, 1.48, -LEAN), strokes: "" },
    sleepMark: false,
    accent: "M10.9 16.45 H13.1",
  },
  working: {
    left: { eyes: capsule(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y + 0.3, HALF_WIDTH, 1.02, LEAN), strokes: "" },
    right: { eyes: capsule(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y + 0.3, HALF_WIDTH, 1.02, -LEAN), strokes: "" },
    sleepMark: false,
    accent: arc(12, 16.05, 1.05, 0.55),
  },
  connecting: {
    left: {
      eyes: halfLid(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42),
      strokes: "",
    },
    right: {
      eyes: halfLid(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y + 0.15, HALF_WIDTH, HALF_HEIGHT * 2 * 0.42),
      strokes: "",
    },
    sleepMark: false,
    eyesOpacity: 0.72,
  },
  waiting: {
    left: { eyes: "", strokes: arc(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y + 0.6, 1.4, -1.8) },
    right: { eyes: capsule(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y, HALF_WIDTH, HALF_HEIGHT, -LEAN), strokes: "" },
    sleepMark: false,
    accent: arc(12, 15.85, 1.25, 0.9),
  },
  failed: {
    left: {
      eyes: "",
      strokes:
        "M" +
        n(GOAT_BOT_EYE_LEFT_X + 1.2) +
        " " +
        n(GOAT_BOT_EYE_Y - 0.3) +
        " L" +
        n(GOAT_BOT_EYE_LEFT_X - 1.2) +
        " " +
        n(GOAT_BOT_EYE_Y + 0.8),
    },
    right: {
      eyes: "",
      strokes:
        "M" +
        n(GOAT_BOT_EYE_RIGHT_X - 1.2) +
        " " +
        n(GOAT_BOT_EYE_Y - 0.3) +
        " L" +
        n(GOAT_BOT_EYE_RIGHT_X + 1.2) +
        " " +
        n(GOAT_BOT_EYE_Y + 0.8),
    },
    sleepMark: false,
    accent: arc(12, 16.6, 1.25, -0.9),
  },
  finished: {
    left: { eyes: "", strokes: arc(GOAT_BOT_EYE_LEFT_X, GOAT_BOT_EYE_Y + 0.9, 1.4, -2.4) },
    right: { eyes: "", strokes: arc(GOAT_BOT_EYE_RIGHT_X, GOAT_BOT_EYE_Y + 0.9, 1.4, -2.4) },
    sleepMark: false,
    accent: arc(12, 15.65, 1.6, 1.45),
  },
  sleeping: {
    left: {
      eyes: "",
      strokes:
        "M" +
        n(GOAT_BOT_EYE_LEFT_X - 1.3) +
        " " +
        n(GOAT_BOT_EYE_Y + 0.4) +
        " H" +
        n(GOAT_BOT_EYE_LEFT_X + 1.3),
    },
    right: {
      eyes: "",
      strokes:
        "M" +
        n(GOAT_BOT_EYE_RIGHT_X - 1.3) +
        " " +
        n(GOAT_BOT_EYE_Y + 0.4) +
        " H" +
        n(GOAT_BOT_EYE_RIGHT_X + 1.3),
    },
    sleepMark: true,
  },
};

export function goatBotSplitHeadArt(state: GoatBotFaceState): SplitGoatBotHeadArt {
  return SPLIT_HEAD_ART[state];
}
