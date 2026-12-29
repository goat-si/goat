// Main and the sandboxed preload share these unscaled window points. AppKit on Tahoe
// measured three 14 pt frames with 9 pt gaps. The pre-Tahoe 6 pt gaps are estimates.

/** "tahoe": macOS 26 and later (Darwin 25+, macOS 27 included). "sequoia": macOS 11-15 (Darwin 20-24). */
export type MacosGeneration = "sequoia" | "tahoe";

export const MACOS_WINDOW_BUTTON_X = 16;
// Use Tahoe's measured half-height until Sequoia has a separate measurement.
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

// Use the macOS product version from process.getSystemVersion() directly.
export function macosGenerationFromSystemVersion(raw: unknown): MacosGeneration | null {
  const major = leadingMajor(raw);
  if (major === null || major < OLDEST_MACOS_MAJOR) return null;
  return major >= TAHOE_MACOS_MAJOR ? "tahoe" : "sequoia";
}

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
