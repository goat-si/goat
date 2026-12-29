import type { FleetMachine, FleetMachineWork, ThreadCounters } from "@goat2/contracts-rs";
import { fleetMachineOnline } from "./fleetMachineState.ts";

export interface MachineThreadCounts {
  readonly running: number;
  readonly attention: number;
  readonly completed?: number;
  readonly completedUnread?: number;
  readonly failed?: number;
  readonly total?: number;
  readonly storeEpoch?: string;
  readonly counterSeq?: number;
}

export interface MachineCounterEntry {
  readonly nodeId: string;
  readonly counts: MachineThreadCounts;
  readonly receivedAtMs: number;
  readonly offline: boolean;
}

/** Orders counter updates by `(storeEpoch, counterSeq)`; unsequenced updates from legacy hosts are accepted. */
export function isCurrentCounterUpdate(prev: MachineThreadCounts, next: MachineThreadCounts): boolean {
  if (prev.storeEpoch !== undefined && next.storeEpoch !== undefined && prev.storeEpoch !== next.storeEpoch) {
    return true;
  }
  if (prev.counterSeq !== undefined && next.counterSeq !== undefined) return next.counterSeq >= prev.counterSeq;
  if (prev.counterSeq === undefined) return true;
  return next.storeEpoch === undefined && next.counterSeq === undefined;
}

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

/** Validates an atomic `ThreadCounters` tally; drops the whole object if any field is missing or invalid. */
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

export function machineCountsOfWork(work: FleetMachineWork): MachineThreadCounts {
  const counters = threadCountersOf(work);
  if (counters === undefined) return { running: work.running, attention: work.attention };
  return counters;
}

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

/** Online, non-cached remote machines with valid host `ThreadCounters` (excludes `localNodeId`). */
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

export const RETIRED_EPOCHS_KEPT = 8;

/** Monotonic per-machine counter store; remembers retired store epochs so delayed frames cannot roll back counts. */
export interface MachineCounterStore {
  apply(key: string, next: MachineCounterEntry): MachineCounterEntry;
  get(key: string): MachineCounterEntry | undefined;
  delete(key: string): void;
  entries(): IterableIterator<[string, MachineCounterEntry]>;
}

export function createMachineCounterStore(): MachineCounterStore {
  const byKey = new Map<string, MachineCounterEntry>();
  const retiredByKey = new Map<string, string[]>();
  // High-water (storeEpoch, counterSeq) per key so an intervening unsequenced update cannot admit a stale seq.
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
      // Only retire when moving between two present epochs; legacy unsequenced updates do not retire an epoch.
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
