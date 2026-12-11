// Sizes of the contribution calendar (UsageTokenHeatmap), kept apart from the chart data so the calendar needs no theme.
const HEATMAP_LONG = { cell: 11, gap: 3 } as const;
const HEATMAP_SHORT = { cell: 22, gap: 4 } as const;
const HEATMAP_SHORT_MAX_WEEKS = 10;
/** The weekday label column left of the calendar grid. */
export const HEATMAP_LABEL_WIDTH = 28;

/** Cell edge, gap and grid width for a number of week columns; past ten weeks the grid scrolls sideways. */
export function heatmapLayout(weeks: number) {
  const { cell, gap } = weeks <= HEATMAP_SHORT_MAX_WEEKS ? HEATMAP_SHORT : HEATMAP_LONG;
  return {
    cell,
    gap,
    step: cell + gap,
    width: Math.max(0, weeks * (cell + gap) - gap),
    scrolls: weeks > HEATMAP_SHORT_MAX_WEEKS,
  };
}
