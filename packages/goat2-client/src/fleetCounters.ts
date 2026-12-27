import type { FleetMachine, FleetMachineWork, ThreadCounters } from "@goat2/contracts-rs";
import { fleetMachineOnline } from "./fleetMachineState.ts";

/**
 * Plane ① machine counters of the 3-Plane Fleet/Card Sync design (FLEET-P1-CLIENT-MONOTONIC-COUNTERS).
 *
 * A machine's host maintains its thread counts. When a host reports them, they are the one source of truth for that
 * machine on every client: cards a client happens to have loaded never raise or lower them (no `Math.max` floor), so
 * Web and Mobile agree, a finished run drops to 0 at once and a detached link does not change them. The counter order
 * `(storeEpoch, counterSeq)` decides which host update is newest; hosts before FLEET-P0B-P1 send neither, and their
 * latest summary wins.
 */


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

function countField(value: unknown): number | undefined {
  return typeof value === "number" && Number.isSafeInteger(value) && value >= 0 ? value : undefined;
}

/**
 * Reads the host's authoritative `ThreadCounters` (#4495) from `source.counters`, the field `FleetMachineWork` and
 * `FleetMachineSummary` carry them in. The counters are one tally taken at one `(storeEpoch, counterSeq)`, so a
 * malformed or incomplete one is dropped whole, never partly used; the caller then falls back to the top-level counts
 * an older host sends.
 */
export function threadCountersOf(source: object): ThreadCounters | undefined {
  const raw = (source as { readonly counters?: unknown }).counters;
  if (typeof raw !== "object" || raw === null) return undefined;
  const c = raw as Readonly<Record<string, unknown>>;
  if (typeof c.storeEpoch !== "string" || c.storeEpoch.length === 0) return undefined;
  const counterSeq = countField(c.counterSeq);
  const running = countField(c.running);
  const attention = countField(c.attention);
  const completed = countField(c.completed);
  const completedUnread = countField(c.completedUnread);
  const failed = countField(c.failed);
  const total = countField(c.total);
  if (
    counterSeq === undefined ||
    running === undefined ||
    attention === undefined ||
    completed === undefined ||
    completedUnread === undefined ||
    failed === undefined ||
    total === undefined
  ) {
    return undefined;
  }
  return { storeEpoch: c.storeEpoch, counterSeq, running, attention, completed, completedUnread, failed, total };
}

/**
 * Reads a host's `FleetMachineWork` as counts: its `ThreadCounters` when it sends them (running and attention
 * included), else the top-level running/attention of a host before #4495.
 */
export function machineCountsOfWork(work: FleetMachineWork): MachineThreadCounts {
  const counters = threadCountersOf(work);
  if (counters === undefined) return { running: work.running, attention: work.attention };
  return counters;
}

/** The counts as the `ThreadCounters` they were read from, when they carry a whole tally. */
export function threadCountersOfCounts(counts: MachineThreadCounts): ThreadCounters | undefined {
  const { storeEpoch, counterSeq, running, attention, completed, completedUnread, failed, total } = counts;
  if (
    storeEpoch === undefined ||
    counterSeq === undefined ||
    completed === undefined ||
    completedUnread === undefined ||
    failed === undefined ||
    total === undefined
  ) {
    return undefined;
  }
  return { storeEpoch, counterSeq, running, attention, completed, completedUnread, failed, total };
}

/** Whether two machines' `ThreadCounters` are the same tally at the same `(storeEpoch, counterSeq)`; both absent is the same. */
export function sameThreadCounters(a: ThreadCounters | undefined, b: ThreadCounters | undefined): boolean {
  if (a === undefined || b === undefined) return a === b;
  return (
    a.storeEpoch === b.storeEpoch &&
    a.counterSeq === b.counterSeq &&
    a.running === b.running &&
    a.attention === b.attention &&
    a.completed === b.completed &&
    a.completedUnread === b.completedUnread &&
    a.failed === b.failed &&
    a.total === b.total
  );
}

/**
 * The remote machines whose counts a client takes from their host: listed online, not switched off here
 * (`fleetMachineOnline`) and not a cached record, with valid
 * `ThreadCounters` on their `work`, keyed by node id. Their loaded cards (whatever links are attached) never change
 * these counts. The local machine (`localNodeId`) is left out: a client counts its own loaded cards.
 */
export function hostCountedRemoteMachines(
  machines: ReadonlyArray<FleetMachine>,
  localNodeId: string,
): ReadonlyMap<string, MachineThreadCounts> {
  const counted = new Map<string, MachineThreadCounts>();
  for (const { status, work, cached } of machines) {
    const nodeId = status.machine.nodeId;
    if (nodeId === localNodeId || !fleetMachineOnline(status) || cached === true || work === undefined) continue;
    if (threadCountersOf(work) === undefined) continue;
    counted.set(nodeId, machineCountsOfWork(work));
  }
  return counted;
}

/** Store epochs a key remembers as retired; a rebuilt host store gets a new epoch, so a few cover delayed frames. */
export const RETIRED_EPOCHS_KEPT = 8;

/**
 * Per-machine counter entries kept through the monotonic reducer, keyed by the client's machine key. Each key also
 * remembers the store epochs it moved away from: a delayed frame of a retired epoch is rejected instead of adopted as a
 * "new" epoch, so e1 -> e2 -> late e1 never flips the counts back.
 */
export interface MachineCounterStore {
  /** Applies an update and returns the entry now held (the previous one when the update is out of order). */
  apply(key: string, next: MachineCounterEntry): MachineCounterEntry;
  get(key: string): MachineCounterEntry | undefined;
  delete(key: string): void;
  entries(): IterableIterator<[string, MachineCounterEntry]>;
}

export function createMachineCounterStore(): MachineCounterStore {
  const byKey = new Map<string, MachineCounterEntry>();
  const retiredByKey = new Map<string, string[]>();
  // The highest (storeEpoch, counterSeq) each key accepted. A legacy or malformed update in between replaces the held
  // counts but not this mark, so a delayed lower sequence of the same epoch is still refused after it.
  const reachedByKey = new Map<string, { readonly storeEpoch: string | undefined; readonly counterSeq: number }>();
  return {
    apply(key, next) {
      const prev = byKey.get(key);
      const retired = retiredByKey.get(key);
      if (next.counts.storeEpoch !== undefined && retired?.includes(next.counts.storeEpoch) && prev !== undefined) {
        return prev;
      }
      const reached = reachedByKey.get(key);
      if (
        prev !== undefined &&
        reached !== undefined &&
        next.counts.counterSeq !== undefined &&
        next.counts.storeEpoch === reached.storeEpoch &&
        next.counts.counterSeq < reached.counterSeq
      ) {
        return prev;
      }
      const held = applyMachineCounterUpdate(prev, next);
      if (held === prev) return held;
      if (held.counts.counterSeq !== undefined) {
        reachedByKey.set(key, { storeEpoch: held.counts.storeEpoch, counterSeq: held.counts.counterSeq });
      }
      const left = prev?.counts.storeEpoch;
      const entered = held.counts.storeEpoch;
      // Only a move to another present epoch retires the old one: a legacy update without an epoch in between says
      // nothing about the host's store, and retiring there would freeze the counts when the epoch carries on.
      if (left !== undefined && entered !== undefined && left !== entered) {
        const kept = [...(retired ?? []).filter((epoch) => epoch !== entered), left];
        retiredByKey.set(key, kept.slice(-RETIRED_EPOCHS_KEPT));
      }
      byKey.set(key, held);
      return held;
    },
    get: (key) => byKey.get(key),
    delete: (key) => {
      byKey.delete(key);
      retiredByKey.delete(key);
      reachedByKey.delete(key);
    },
    entries: () => byKey.entries(),
  };
}

/**
 * Passes every machine's `work` of one fleet update through `store` (keyed by node id) as the update arrives, and
 * returns the machines with each work holding the counts the store kept: an out-of-order update shows the newer
 * counts it lost to. Run it on every feed frame before the fleet is published, so a burst of frames between two
 * renders is still ordered. A machine whose work was accepted keeps its object; nodes no longer listed are dropped.
 */
export function orderFleetMachines(
  store: MachineCounterStore,
  machines: ReadonlyArray<FleetMachine>,
  nowMs: number,
): ReadonlyArray<FleetMachine> {
  const listed = new Set(machines.map(({ status }) => status.machine.nodeId));
  for (const [key] of [...store.entries()]) {
    if (!listed.has(key)) store.delete(key);
  }
  let changed = false;
  const ordered = machines.map((machine) => {
    const { status, work } = machine;
    if (work === undefined) return machine;
    const next: MachineCounterEntry = {
      nodeId: status.machine.nodeId,
      counts: machineCountsOfWork(work),
      receivedAtMs: nowMs,
      offline: !fleetMachineOnline(status),
    };
    const held = store.apply(status.machine.nodeId, next);
    if (held === next) return machine;
    changed = true;
    const counters = threadCountersOfCounts(held.counts);
    return {
      ...machine,
      work: {
        running: held.counts.running,
        attention: held.counts.attention,
        agents: work.agents,
        ...(counters !== undefined ? { counters } : {}),
      },
    };
  });
  return changed ? ordered : machines;
}
