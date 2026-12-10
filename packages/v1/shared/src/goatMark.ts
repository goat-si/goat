// Moved to @goat2/client (Cut 2C): apps/mobile imports it from there; v1 callers keep this path.
export * from "@goat2/client/goat-mark";
import {
  GOAT_MARK_HORNS_PATH,
  GOAT_MARK_HORNS_SOFTEN_WIDTH,
  GOAT_MARK_PEAK_PATH,
  GOAT_MARK_PEAK_WIDTH,
} from "@goat2/client/goat-mark";

// No production caller outside v1 uses these, so they stay with v1 instead of shipping in @goat2/client without a caller.
/** The mark's geometry lives on a 24-unit grid. */
export const GOAT_MARK_GRID = 24;

/** SVG elements for the mark in one color, for scripts and static assets. */
export function goatMarkSvgElements(color: string): string {
  return (
    `<path d="${GOAT_MARK_HORNS_PATH}" fill="${color}" stroke="${color}" stroke-width="${GOAT_MARK_HORNS_SOFTEN_WIDTH}" stroke-linejoin="round"/>` +
    `<path d="${GOAT_MARK_PEAK_PATH}" fill="none" stroke="${color}" stroke-width="${GOAT_MARK_PEAK_WIDTH}" stroke-linecap="round" stroke-linejoin="round"/>`
  );
}
