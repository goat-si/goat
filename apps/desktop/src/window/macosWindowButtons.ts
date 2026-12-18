// The macOS window buttons (traffic lights) by macOS generation, in window points. No imports: the sandboxed preload
// bundles this file to tell the page where the buttons end, and main places them with the same numbers.
//
// Measured with AppKit on macOS 26.6 (Darwin 25.6): standardWindowButton frames are 14 x 14 pt, 9 pt apart, so the
// group is 3 * 14 + 2 * 9 = 60 pt wide. Before Tahoe (macOS 11-15, Big Sur to Sequoia) the buttons are 12 pt circles
// in 14 pt wide frames, 6 pt apart (a 20 pt pitch): 3 * 14 + 2 * 6 = 54 pt (not measured here: no Sequoia machine).
// Electron's WindowButtonsProxy redraw lays the three frames out from x with the native width and gap, so the group's
// right edge is x + group width. The buttons never scale with the page zoom; the page divides by its zoom factor
// instead (apps/web/src/lib/windowControlsOverlay.ts).

/** "tahoe": macOS 26 and later (Darwin 25+, macOS 27 included). "sequoia": macOS 11-15 (Darwin 20-24). */
export type MacosGeneration = "sequoia" | "tahoe";

/** Left edge of the close button (trafficLightPosition.x / setWindowButtonPosition x). */
export const MACOS_WINDOW_BUTTON_X = 16;
/**
 * Half the native button height Electron centres in the 40 px top bar (y = 20 - 7). Measured on Tahoe and kept for
 * every generation (owner 2026-12-18: no Sequoia-only value until a Sequoia machine measures one).
 */
export const MACOS_WINDOW_BUTTON_RADIUS = 7;

const TAHOE_MACOS_MAJOR = 26;
const OLDEST_MACOS_MAJOR = 11;

const BUTTON_GROUP_WIDTH: Readonly<Record<MacosGeneration, number>> = Object.freeze({ sequoia: 54, tahoe: 60 });

function leadingMajor(raw: unknown): number | null {
  if (typeof raw !== "string") return null;
  const match = /^\s*(\d+)(?:\.\d+)*\s*$/u.exec(raw);
  if (match === null) return null;
  const major = Number(match[1]);
  return Number.isSafeInteger(major) ? major : null;
}

/**
 * From the macOS product version (process.getSystemVersion(), e.g. "26.6.2" or "15.7"); null when it is not one.
 * macOS 26 Tahoe runs Darwin 25 and macOS 15 Sequoia Darwin 24; the product version needs no kernel mapping.
 */
export function macosGenerationFromSystemVersion(raw: unknown): MacosGeneration | null {
  const major = leadingMajor(raw);
  if (major === null || major < OLDEST_MACOS_MAJOR) return null;
  return major >= TAHOE_MACOS_MAJOR ? "tahoe" : "sequoia";
}

/** What the page needs to keep its top-left controls clear of the native buttons. */
export interface MacosTitlebarMetrics {
  readonly generation: MacosGeneration;
  /** Right edge of the zoom (green) button in window points, independent of the page zoom. */
  readonly buttonsRightEdge: number;
}

export function macosWindowButtonsRightEdge(generation: MacosGeneration): number {
  return MACOS_WINDOW_BUTTON_X + BUTTON_GROUP_WIDTH[generation];
}

/** The metrics for a macOS product version; null for anything that is not one (the page then assumes Tahoe). */
export function readMacosTitlebarMetrics(systemVersion: unknown): MacosTitlebarMetrics | null {
  const generation = macosGenerationFromSystemVersion(systemVersion);
  return generation === null ? null : { generation, buttonsRightEdge: macosWindowButtonsRightEdge(generation) };
}
