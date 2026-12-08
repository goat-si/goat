import type { FleetMachineWork } from "@goat2/contracts-rs";

/**
 * Plane ① machine counters of the 3-Plane Fleet/Card Sync design (FLEET-P1-CLIENT-MONOTONIC-COUNTERS).
 *
 * A machine's host maintains its thread counts. When a host reports them, they are the one source of truth for that
 * machine on every client: cards a client happens to have loaded never raise or lower them (no `Math.max` floor), so
 * Web and Mobile agree, a finished run drops to 0 at once and a detached link does not change them. The counter order
 * `(storeEpoch, counterSeq)` decides which host update is newest; hosts before FLEET-P0B-P1 send neither, and their
 * latest summary wins.
 */

/** A counter update at most this old is "live". */
export const COUNTER_LIVE_MS = 5_000;
/** A counter update at most this old is "recent"; anything older is "stale". */
export const COUNTER_RECENT_MS = 60_000;

export interface MachineThreadCounts {
  readonly running: number;
  readonly attention: number;
  readonly completed?: number;
  readonly completedUnread?: number;
  readonly failed?: number;
  readonly total?: number;
  /** Identity of the host's counter store; a new value means the host rebuilt its counters and `counterSeq` restarts. */
  readonly storeEpoch?: string;
  /** The host's counter sequence within `storeEpoch`; never decreases for one epoch. */
  readonly counterSeq?: number;
}

export interface MachineCounterEntry {
  readonly nodeId: string;
  readonly counts: MachineThreadCounts;
  /** Client clock time the update arrived. */
  readonly receivedAtMs: number;
  readonly offline: boolean;
}

export type CounterFreshness = "live" | "recent" | "stale";

export function counterFreshness(entry: MachineCounterEntry, nowMs: number): CounterFreshness {
  if (entry.offline) return "stale";
  const age = nowMs - entry.receivedAtMs;
  if (age <= COUNTER_LIVE_MS) return "live";
  if (age <= COUNTER_RECENT_MS) return "recent";
  return "stale";
}

/**
 * Whether `next` is at least as new as `prev`:
 * - a different `storeEpoch` (both present) is a rebuilt host store and is adopted whole;
 * - within one epoch (or with no epochs) and both sequenced, only `next.counterSeq >= prev.counterSeq` is accepted;
 * - an update without counter fields (a host before FLEET-P0B-P1) is the host's latest summary and is accepted;
 * - an unsequenced update for a store that already sent a sequence cannot be ordered and is rejected.
 */
export function isCurrentCounterUpdate(prev: MachineThreadCounts, next: MachineThreadCounts): boolean {
  if (prev.storeEpoch !== undefined && next.storeEpoch !== undefined && prev.storeEpoch !== next.storeEpoch) {
    return true;
  }
  if (prev.counterSeq !== undefined && next.counterSeq !== undefined) return next.counterSeq >= prev.counterSeq;
  if (prev.counterSeq === undefined) return true;
  return next.storeEpoch === undefined && next.counterSeq === undefined;
}

/**
 * The monotonic reducer: `next` replaces `prev` atomically when it is current, otherwise `prev` is returned as is
 * (the same object, so a caller can tell nothing changed). Counts are never combined.
 */
export function applyMachineCounterUpdate(
  prev: MachineCounterEntry | undefined,
  next: MachineCounterEntry,
): MachineCounterEntry {
  if (prev === undefined) return next;
  return isCurrentCounterUpdate(prev.counts, next.counts) ? next : prev;
}

export type MachineCountsSource = "host" | "loaded";

export interface ResolvedMachineCounts {
  readonly counts: MachineThreadCounts;
  readonly source: MachineCountsSource;
}

/**
 * The counts a client shows for one machine: the host's when it reports them (the single source of truth, whatever
 * cards are loaded), and the counts derived from loaded cards only for a host that reports none (a host before the
 * fleet summary carried work, or the local environment before its first status).
 */
export function resolveAuthoritativeMachineCounts(
  entry: Pick<MachineCounterEntry, "counts"> | undefined,
  fallbackLoadedCounts: MachineThreadCounts,
): ResolvedMachineCounts {
  return entry === undefined
    ? { counts: fallbackLoadedCounts, source: "loaded" }
    : { counts: entry.counts, source: "host" };
}

export interface FleetCounterAggregate {
  readonly running: number;
  readonly attention: number;
  /** Sum over the non-stale machines that report it; omitted when none does. */
  readonly completed?: number;
  readonly completedUnread?: number;
  /** Machines left out of the sums because they are offline or their last update is older than `COUNTER_RECENT_MS`. */
  readonly staleMachines: number;
}

/** Fleet totals over live and recent machines; stale machines are counted apart, never summed in. */
export function aggregateFleetCounts(
  entries: Iterable<MachineCounterEntry>,
  nowMs: number,
): FleetCounterAggregate {
  let running = 0;
  let attention = 0;
  let completed: number | undefined;
  let completedUnread: number | undefined;
  let staleMachines = 0;
  for (const entry of entries) {
    if (counterFreshness(entry, nowMs) === "stale") {
      staleMachines += 1;
      continue;
    }
    running += entry.counts.running;
    attention += entry.counts.attention;
    if (entry.counts.completed !== undefined) completed = (completed ?? 0) + entry.counts.completed;
    if (entry.counts.completedUnread !== undefined) {
      completedUnread = (completedUnread ?? 0) + entry.counts.completedUnread;
    }
  }
  return {
    running,
    attention,
    ...(completed !== undefined ? { completed } : {}),
    ...(completedUnread !== undefined ? { completedUnread } : {}),
    staleMachines,
  };
}

function countField(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

/**
 * Reads a host's `FleetMachineWork` as counts, taking the Plane ① fields (completed, completedUnread, failed, total,
 * storeEpoch, counterSeq) when the host sends them, so clients pick them up once the host does without a migration.
 * A malformed optional field is left out, never guessed.
 */
export function machineCountsOfWork(work: FleetMachineWork): MachineThreadCounts {
  const extra = work as FleetMachineWork & Readonly<Record<string, unknown>>;
  const completed = countField(extra.completed);
  const completedUnread = countField(extra.completedUnread);
  const failed = countField(extra.failed);
  const total = countField(extra.total);
  const counterSeq = countField(extra.counterSeq);
  const storeEpoch =
    typeof extra.storeEpoch === "string" && extra.storeEpoch.length > 0 ? extra.storeEpoch : undefined;
  return {
    running: work.running,
    attention: work.attention,
    ...(completed !== undefined ? { completed } : {}),
    ...(completedUnread !== undefined ? { completedUnread } : {}),
    ...(failed !== undefined ? { failed } : {}),
    ...(total !== undefined ? { total } : {}),
    ...(storeEpoch !== undefined ? { storeEpoch } : {}),
    ...(counterSeq !== undefined ? { counterSeq } : {}),
  };
}

/** Per-machine counter entries kept through the monotonic reducer, keyed by the client's machine key. */
export interface MachineCounterStore {
  /** Applies an update and returns the entry now held (the previous one when the update is out of order). */
  apply(key: string, next: MachineCounterEntry): MachineCounterEntry;
  get(key: string): MachineCounterEntry | undefined;
  delete(key: string): void;
  entries(): IterableIterator<[string, MachineCounterEntry]>;
}

export function createMachineCounterStore(): MachineCounterStore {
  const byKey = new Map<string, MachineCounterEntry>();
  return {
    apply(key, next) {
      const prev = byKey.get(key);
      const held = applyMachineCounterUpdate(prev, next);
      if (held !== prev) byKey.set(key, held);
      return held;
    },
    get: (key) => byKey.get(key),
    delete: (key) => void byKey.delete(key),
    entries: () => byKey.entries(),
  };
}
