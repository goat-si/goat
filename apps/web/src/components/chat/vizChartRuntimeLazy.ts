// Isolated async chunk so non-chart `live-html` widgets pay 0 KB in the initial bundle.
import {
  GOAT_VIZ_CHART_RUNTIME_JS,
  needsChartRuntime,
  rewriteExternalChartScripts,
} from "@goat2/client/viz-chart-runtime";

export { needsChartRuntime, rewriteExternalChartScripts };

export function loadVizChartRuntime(): string {
  return GOAT_VIZ_CHART_RUNTIME_JS;
}
