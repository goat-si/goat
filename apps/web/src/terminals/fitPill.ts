// The last client to resize the shared PTY controls its grid.
// Without an explicit leader, allow one cell for font rounding.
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

export function showFitPill(control: GridControl, live: boolean): boolean {
  return live && control === "elsewhere";
}
