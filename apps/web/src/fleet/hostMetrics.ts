import type { HostSample } from "@goat2/contracts-rs";

/** Windows reports CPU usage without a one-minute load. Keep Unix load uncapped for Settings. */
export function machineLoadPercent(sample: HostSample): number {
  return sample.loadPerCore == null ? sample.cpuPercent : Math.round(sample.loadPerCore * 100);
}
