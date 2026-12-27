import type { FleetMachine, FleetSnapshot } from "@goat2/client/runtime/state/fleet";
import {
  FLEET_HEAT_LABEL,
  FLEET_HEAT_THRESHOLDS,
  fleetMachineHeat,
  matchFleetHostEntries,
  type FleetMachineHeat,
} from "@goat2/client/runtime/state/fleetHeat";
import type { FleetHeatTier } from "@goat2/client/fleet-rows";
import { cpuPercent, loadPerCore } from "@goat2/client/host-metrics";
import type { EnvironmentId, HostStatusEntry } from "@goat2/contracts";

/** What one environment answered about itself and the SSH hosts it reaches. */
export interface FleetHostRead {
  readonly environmentId: EnvironmentId;
  readonly hosts: ReadonlyArray<HostStatusEntry>;
}

/** Ten minutes of 15 s samples. */
const HOST_HISTORY_CAPACITY = 40;
/** Samples older than this are dropped, so a host that went quiet stops drawing an old line. */
const HOST_HISTORY_MAX_AGE_MS = 10 * 60_000;

export function pushBounded<T>(
  list: ReadonlyArray<T>,
  item: T,
  capacity: number,
): ReadonlyArray<T> {
  if (capacity <= 0) return [];
  return [...list.slice(Math.max(0, list.length + 1 - capacity)), item];
}

/**
 * Percentages from 0 to 100; load is the one-minute average. Null where the host sent none.
 * `at` is the host's own clock and only tells samples apart; `seenAt` is this client's clock,
 * so retention and ages hold when a host's clock is off.
 */
export interface HostSample {
  readonly at: number;
  readonly seenAt: number;
  readonly cpu: number | null;
  readonly memory: number | null;
  readonly load: number | null;
}

export type HostHistory = ReadonlyMap<string, ReadonlyArray<HostSample>>;

export const hostSourceKey = (environmentId: EnvironmentId, host: string | null) =>
  environmentId + "\u0000" + (host ?? "");

const percent = (value: number) => Math.min(100, Math.max(0, value * 100));

function sampleOf(metrics: NonNullable<HostStatusEntry["metrics"]>, seenAt: number): HostSample {
  return {
    at: metrics.sampledAt,
    seenAt,
    cpu: metrics.cpuUtilization === null ? null : percent(metrics.cpuUtilization),
    memory:
      metrics.totalMemoryBytes > 0
        ? percent(1 - metrics.availableMemoryBytes / metrics.totalMemoryBytes)
        : null,
    load: metrics.loadAvg?.oneMinute ?? null,
  };
}

/**
 * Appends each reachable host's newest sample. A repeated `sampledAt` (a cached read) adds
 * nothing, so recording the same reads twice is a no-op and returns the same map. Last-known
 * metrics of an unreachable host are not new readings and are not recorded.
 */
export function recordHostSamples(
  history: HostHistory,
  reads: ReadonlyArray<FleetHostRead>,
  now: number,
  capacity = HOST_HISTORY_CAPACITY,
): HostHistory {
  let next: Map<string, ReadonlyArray<HostSample>> | null = null;
  const cutoff = now - HOST_HISTORY_MAX_AGE_MS;
  for (const [key, samples] of history) {
    if (samples.length > 0 && samples[0]!.seenAt >= cutoff) continue;
    const kept = samples.filter((sample) => sample.seenAt >= cutoff);
    next ??= new Map(history);
    if (kept.length === 0) next.delete(key);
    else next.set(key, kept);
  }
  for (const read of reads) {
    for (const entry of read.hosts) {
      if (entry.reachability !== "ok" || entry.metrics === undefined) continue;
      const key = hostSourceKey(read.environmentId, entry.host);
      const samples = (next ?? history).get(key) ?? [];
      if (samples.some((sample) => sample.at === entry.metrics!.sampledAt)) continue;
      next ??= new Map(history);
      next.set(key, pushBounded(samples, sampleOf(entry.metrics, now), capacity));
    }
  }
  return next ?? history;
}

export type FleetHostTone = "ok" | "stale" | "unreachable" | "unsupported" | "none";

export interface FleetHostRow {
  readonly key: string;
  readonly label: string;
  /** Null for a host a read reported that is not a Fleet machine. */
  readonly machineId: string | null;
  /** Where its metrics came from; null when no read describes it. */
  readonly sourceKey: string | null;
  readonly entry: HostStatusEntry | null;
  readonly tone: FleetHostTone;
}

function toneOf(entry: HostStatusEntry | null): FleetHostTone {
  if (entry === null) return "none";
  if (entry.reachability === "ok") return "ok";
  if (entry.reachability === "unsupported") return "unsupported";
  return entry.lastKnown === true && entry.metrics !== undefined ? "stale" : "unreachable";
}

/**
 * One row per Fleet machine, matched by the same rule as the graph's heat
 * (matchFleetHostEntries), so a row and its node never describe different hosts.
 * Hosts a read reported that no machine claims follow under their alias, except the
 * primary's entries for this client's own SSH aliases, which are machines already listed.
 */
export function fleetHostRows(input: {
  readonly machines: ReadonlyArray<FleetMachine>;
  readonly sshAliases: ReadonlyMap<EnvironmentId, ReadonlyArray<string>>;
  readonly reports: ReadonlyMap<EnvironmentId, ReadonlyArray<HostStatusEntry>>;
  readonly primaryEnvironmentId: EnvironmentId | null;
  /**
   * Servers that read the primary's SSH config, such as the headless server SSH launches keep
   * beside the desktop's, so their entries for this client's aliases are machines already
   * listed too. Defaults to the primary alone.
   */
  readonly sharedSshConfigEnvironmentIds?: ReadonlySet<EnvironmentId>;
  /** Boat machines Fleet leaves out, so their readings are not listed as other hosts. */
  readonly hidden?: {
    readonly routes: FleetSnapshot["hiddenRoutes"];
    readonly cloudAliases: FleetSnapshot["hiddenCloudAliases"];
  };
}): ReadonlyArray<FleetHostRow> {
  const matched = matchFleetHostEntries(input);
  const sourceOf = new Map<HostStatusEntry, string>();
  for (const [environmentId, hosts] of input.reports) {
    for (const entry of hosts) sourceOf.set(entry, hostSourceKey(environmentId, entry.host));
  }
  const claimed = new Set<string>();
  // An alias the graph resolved to a machine is that machine, under whichever server reported it.
  for (const machine of input.machines) {
    for (const route of machine.reportedAliases) claimed.add(hostSourceKey(route.via, route.alias));
  }
  for (const route of input.hidden?.routes ?? [])
    claimed.add(hostSourceKey(route.via, route.alias));
  const hiddenAliases = new Set(input.hidden?.cloudAliases);
  const rows: FleetHostRow[] = input.machines.map((machine) => {
    const entry = matched.get(machine.id) ?? null;
    const sourceKey = entry === null ? null : (sourceOf.get(entry) ?? null);
    if (sourceKey !== null) claimed.add(sourceKey);
    return {
      key: machine.id,
      label: machine.label,
      machineId: machine.id,
      sourceKey,
      entry,
      tone: toneOf(entry),
    };
  });
  const ownAliases = new Set([...input.sshAliases.values()].flat());
  const readsClientAliases = (environmentId: EnvironmentId) =>
    environmentId === input.primaryEnvironmentId ||
    input.sharedSshConfigEnvironmentIds?.has(environmentId) === true;
  for (const [environmentId, hosts] of input.reports) {
    for (const entry of hosts) {
      if (entry.host === null) continue;
      const key = hostSourceKey(environmentId, entry.host);
      if (claimed.has(key) || hiddenAliases.has(entry.host)) continue;
      if (readsClientAliases(environmentId) && ownAliases.has(entry.host)) continue;
      claimed.add(key);
      rows.push({
        key,
        label: entry.host,
        machineId: null,
        sourceKey: key,
        entry,
        tone: toneOf(entry),
      });
    }
  }
  return rows;
}

/**
 * A reading's tier on the graph's thresholds. Without the graph's hysteresis: a value is
 * colored by what it is now, while the node's ring holds its tier through small dips.
 */
export function signalTier(
  key: keyof typeof FLEET_HEAT_THRESHOLDS,
  value: number | null,
): FleetHeatTier {
  if (value === null) return "normal";
  const threshold = FLEET_HEAT_THRESHOLDS[key];
  if (value >= threshold.burning) return "burning";
  if (value >= threshold.hot) return "hot";
  return value >= threshold.warm ? "warm" : "normal";
}

const TIER_RANK: Record<FleetHeatTier, number> = { normal: 0, warm: 1, hot: 2, burning: 3 };

export interface HottestHost {
  readonly row: FleetHostRow;
  /** The machine's tier as the graph shows it, or the reading's own for a host with no node. */
  readonly tier: FleetHeatTier;
  readonly cpu: number | null;
  readonly loadPerCore: number | null;
}

/** The hottest host's headline reading: CPU, else load per core, else the tier memory or quota set. */
export function hottestReading(hottest: HottestHost): string {
  if (hottest.cpu !== null) return hottest.cpu + "%";
  if (hottest.loadPerCore !== null) return hottest.loadPerCore.toFixed(1) + "/core";
  return FLEET_HEAT_LABEL[hottest.tier];
}

/** The reachable host working hardest: highest heat tier, then CPU, then load per core. */
export function hottestHost(
  rows: ReadonlyArray<FleetHostRow>,
  heat: ReadonlyMap<string, FleetMachineHeat>,
): HottestHost | null {
  let best: { host: HottestHost; score: readonly [number, number] } | null = null;
  for (const row of rows) {
    const metrics = row.entry?.metrics;
    if (row.tone !== "ok" || metrics === undefined) continue;
    const cpu = cpuPercent(metrics);
    const perCore = loadPerCore(metrics);
    const tier =
      (row.machineId === null ? undefined : heat.get(row.machineId)?.tier) ??
      fleetMachineHeat(row.entry!).tier;
    const score = [
      TIER_RANK[tier],
      cpu ?? (perCore === null ? -1 : Math.min(100, perCore * 100)),
    ] as const;
    if (
      best === null ||
      score[0] > best.score[0] ||
      (score[0] === best.score[0] && score[1] > best.score[1])
    ) {
      best = { host: { row, tier, cpu, loadPerCore: perCore }, score };
    }
  }
  return best?.host ?? null;
}


/**
 * One SVG path for a series in a width x height box, values from 0 to `max`. Gaps (null) break
 * the line; a single value draws a short level stroke so it still reads as a reading.
 */
export function sparklinePath(
  values: ReadonlyArray<number | null>,
  width: number,
  height: number,
  max: number,
  slots = HOST_HISTORY_CAPACITY,
): string {
  if (values.length === 0 || max <= 0) return "";
  const step = width / Math.max(1, slots - 1);
  const offset = width - step * (values.length - 1);
  const y = (value: number) =>
    +(height - (Math.min(max, Math.max(0, value)) / max) * height).toFixed(2);
  const parts: string[] = [];
  let open = false;
  values.forEach((value, index) => {
    if (value === null) {
      open = false;
      return;
    }
    const x = +(offset + step * index).toFixed(2);
    parts.push((open ? "L" : "M") + x + " " + y(value));
    open = true;
  });
  if (values.length === 1 && values[0] !== null) {
    const level = y(values[0]!);
    return "M" + +(width - step).toFixed(2) + " " + level + "L" + width + " " + level;
  }
  return parts.join("");
}
