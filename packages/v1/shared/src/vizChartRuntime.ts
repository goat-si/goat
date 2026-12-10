// Moved to @goat2/client (Cut 2A): the web seam imports it from there; v1 callers keep this path.
export * from "@goat2/client/viz-chart-runtime";

// Only v1 tests call these, so they stay with v1 instead of shipping in @goat2/client without a caller.
export const GOAT_VIZ_CHART_RUNTIME_MAX_BYTES = 14_000;
