// Viewport-safe draggable Orb positioning with WCO topbar inset clamping and keyboard nudging.

export interface OrbPoint {
  readonly x: number;
  readonly y: number;
}

export interface OrbSize {
  readonly width: number;
  readonly height: number;
}

export interface OrbViewportBounds {
  readonly viewportWidth: number;
  readonly viewportHeight: number;
  readonly topbarHeight: number;
  readonly safeMargin?: number | undefined;
}

const STORAGE_KEY = "goat2:live-voice-orb-pos:v1";
/** The Live pill at its widest (44px high, 240 to 340px wide by its one line of text): positions are clamped
 * against this, so the pill never leaves the viewport when its line grows. */
export const LIVE_PILL_SIZE: OrbSize = Object.freeze({ width: 340, height: 44 });
export const DEFAULT_ORB_SAFE_MARGIN = 16;
const DEFAULT_NUDGE_STEP = 16;
const SHIFT_NUDGE_STEP = 40;

export function clampOrbPosition(
  pos: OrbPoint,
  size: OrbSize,
  bounds: OrbViewportBounds,
): OrbPoint {
  const margin = bounds.safeMargin ?? DEFAULT_ORB_SAFE_MARGIN;
  const minX = margin;
  const maxX = Math.max(minX, bounds.viewportWidth - size.width - margin);
  const minY = Math.max(margin, bounds.topbarHeight + margin);
  const maxY = Math.max(minY, bounds.viewportHeight - size.height - margin);
  return {
    x: Math.round(Math.min(maxX, Math.max(minX, pos.x))),
    y: Math.round(Math.min(maxY, Math.max(minY, pos.y))),
  };
}

/** Places the docked Orb cleanly in the top-right safe corner so it never covers the composer or sidebar. */
export function defaultDockedOrbPosition(size: OrbSize, bounds: OrbViewportBounds): OrbPoint {
  const margin = bounds.safeMargin ?? DEFAULT_ORB_SAFE_MARGIN;
  return clampOrbPosition(
    {
      x: bounds.viewportWidth - size.width - margin,
      y: bounds.topbarHeight + margin,
    },
    size,
    bounds,
  );
}

export function nudgeOrbPosition(
  current: OrbPoint,
  key: string,
  shiftKey: boolean,
  size: OrbSize,
  bounds: OrbViewportBounds,
): OrbPoint | null {
  const step = shiftKey ? SHIFT_NUDGE_STEP : DEFAULT_NUDGE_STEP;
  switch (key) {
    case "ArrowLeft":
      return clampOrbPosition({ x: current.x - step, y: current.y }, size, bounds);
    case "ArrowRight":
      return clampOrbPosition({ x: current.x + step, y: current.y }, size, bounds);
    case "ArrowUp":
      return clampOrbPosition({ x: current.x, y: current.y - step }, size, bounds);
    case "ArrowDown":
      return clampOrbPosition({ x: current.x, y: current.y + step }, size, bounds);
    case "Home":
      return defaultDockedOrbPosition(size, bounds);
    default:
      return null;
  }
}

export function readPersistedOrbPosition(): OrbPoint | null {
  if (typeof localStorage === "undefined") return null;
  try {
    const raw = localStorage.getItem(STORAGE_KEY);
    if (!raw) return null;
    const parsed: unknown = JSON.parse(raw);
    if (typeof parsed !== "object" || parsed === null) return null;
    const rec = parsed as Record<string, unknown>;
    if (typeof rec["x"] !== "number" || typeof rec["y"] !== "number") return null;
    if (!Number.isFinite(rec["x"]) || !Number.isFinite(rec["y"])) return null;
    return { x: rec["x"], y: rec["y"] };
  } catch {
    return null;
  }
}

export function writePersistedOrbPosition(pos: OrbPoint): void {
  if (typeof localStorage === "undefined") return;
  try {
    localStorage.setItem(STORAGE_KEY, JSON.stringify({ x: Math.round(pos.x), y: Math.round(pos.y) }));
  } catch {
    // Ignore restricted storage environments.
  }
}

export function readWorkspaceTopbarHeight(): number {
  if (typeof window === "undefined" || typeof document === "undefined") return 40;
  try {
    const raw = getComputedStyle(document.documentElement)
      .getPropertyValue("--workspace-topbar-height")
      .trim();
    const parsed = Number.parseFloat(raw);
    return Number.isFinite(parsed) && parsed >= 0 ? parsed : 40;
  } catch {
    return 40;
  }
}
