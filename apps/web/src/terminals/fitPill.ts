// The multi-viewer Fit pill (lane T2): a shared PTY has one grid, and the last client to size it leads. When another
// device leads (lane T3's `leads: false`), or the shared grid is clearly smaller than what this pane would fit, the
// pane says so and a click reclaims the size for this pane. A one-cell difference is font rounding, not another
// viewer, so it never shows the pill. Pure.
export interface Grid {
  readonly cols: number;
  readonly rows: number;
}

export type GridControl = "elsewhere" | "here" | "unknown";

/** Cells of slack before a smaller shared grid counts as another viewer's. */
export const GRID_SLACK = 2;

export function gridControl(input: { readonly leads?: boolean | undefined; readonly sharedGrid?: Grid | null | undefined; readonly localGrid?: Grid | null | undefined }): GridControl {
  if (input.leads === false) return "elsewhere";
  if (input.leads === true) return "here";
  const shared = input.sharedGrid;
  const local = input.localGrid;
  if (!shared || !local) return "unknown";
  return local.cols - shared.cols >= GRID_SLACK || local.rows - shared.rows >= GRID_SLACK ? "elsewhere" : "here";
}

/** The pill shows only for a live terminal that another client sizes. */
export function showFitPill(control: GridControl, live: boolean): boolean {
  return live && control === "elsewhere";
}
