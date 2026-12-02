import type { GoatHostStatusResult, HostStatusEntry } from "@goat/contracts";

const jsonBytes = (value: unknown): number => Buffer.byteLength(JSON.stringify(value), "utf8");

const OMITTED_METRICS_NOTICE = {
  section: "metrics",
  message:
    "Omitted to fit response budget; call host.status with host or local:true for this host's full metrics.",
} as const;

const withOmittedMetrics = (entry: HostStatusEntry) => [
  ...(entry.omittedMetrics ?? []),
  ...(entry.metrics === undefined ? [] : [OMITTED_METRICS_NOTICE]),
];

const summaryOnlyEntry = (entry: HostStatusEntry): HostStatusEntry => {
  const omittedMetrics = withOmittedMetrics(entry);
  return {
    host: entry.host,
    reachability: entry.reachability,
    ...(entry.lastKnown === undefined ? {} : { lastKnown: entry.lastKnown }),
    ...(entry.serverVersion === undefined ? {} : { serverVersion: entry.serverVersion }),
    ...(entry.compatibility === undefined ? {} : { compatibility: entry.compatibility }),
    ...(entry.pressure === undefined ? {} : { pressure: entry.pressure }),
    ...(entry.message === undefined ? {} : { message: entry.message }),
    ...(omittedMetrics.length === 0 ? {} : { omittedMetrics }),
  };
};

const minimalEntry = (entry: HostStatusEntry): HostStatusEntry => {
  const omittedMetrics = withOmittedMetrics(entry);
  return {
    host: entry.host,
    reachability: entry.reachability,
    ...(omittedMetrics.length === 0 ? {} : { omittedMetrics }),
  };
};

/**
 * Compacts an oversized multi-host fan-out GoatHostStatusResult so it stays schema-valid,
 * preserves the full `placement` ranking, and explicitly marks omitted per-host metrics instead
 * of substituting empty arrays. Single-host reads stay whole so targeted recovery always works.
 */
export const compactHostStatusForBudget = (
  result: GoatHostStatusResult,
  maxBytes: number,
): GoatHostStatusResult => {
  if (result.hosts.length <= 1 || jsonBytes(result) <= maxBytes) return result;
  const placement = result.placement === undefined ? {} : { placement: result.placement };
  const summary: GoatHostStatusResult = {
    hosts: result.hosts.map(summaryOnlyEntry),
    ...placement,
  };
  if (jsonBytes(summary) <= maxBytes) return summary;
  return {
    hosts: result.hosts.map(minimalEntry),
    ...placement,
  };
};
