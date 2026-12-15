// Turns one host status sample into the CPU, memory and load numbers the Fleet hosts list shows. Same arithmetic as
// GOAT 1's cpuPercent, memoryPercent and loadPerCore in packages/client-runtime/src/state/host-metrics.ts, kept
// local so the seam does not call into the lifted v1 packages (the metrics type is a type-only import, erased at build time).
import type { HostStatusMetrics } from "@goat2/contracts";
import type { HostSample } from "@goat2/contracts-rs";

/** Windows reports CPU usage without a one-minute load. Keep Unix load uncapped for Settings. */
export function machineLoadPercent(sample: HostSample): number {
  return sample.loadPerCore == null ? sample.cpuPercent : Math.round(sample.loadPerCore * 100);
}

const clampPercent = (value: number) => Math.min(100, Math.max(0, Math.round(value)));

/** Share of the total in use, 0 to 100, from the free amount; null when the total is not a positive number. */
function usedPercent(availableBytes: number, totalBytes: number): number | null {
  if (!(totalBytes > 0)) return null;
  return clampPercent((1 - availableBytes / totalBytes) * 100);
}

export function cpuPercent(metrics: Pick<HostStatusMetrics, "cpuUtilization">): number | null {
  return metrics.cpuUtilization === null ? null : clampPercent(metrics.cpuUtilization * 100);
}

export function memoryPercent(
  metrics: Pick<HostStatusMetrics, "availableMemoryBytes" | "totalMemoryBytes">,
): number | null {
  return usedPercent(metrics.availableMemoryBytes, metrics.totalMemoryBytes);
}

/** One-minute load average divided by the core count; null when the host reports no load or no cores. */
export function loadPerCore(
  metrics: Pick<HostStatusMetrics, "loadAvg" | "cpuCount">,
): number | null {
  if (metrics.loadAvg === null || !(metrics.cpuCount > 0)) return null;
  return metrics.loadAvg.oneMinute / metrics.cpuCount;
}
