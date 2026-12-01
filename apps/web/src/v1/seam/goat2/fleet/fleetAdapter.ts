// GOAT 2 fleet feed -> the shapes v1's Fleet components draw (lane R-E). The host sends whole machine records with
// its own counters (PRD perf.md #14: no thread walk in the client), so this is one pass over machines, cached by the
// snapshot's identity: an unchanged snapshot returns the same objects and the memoized graph does not redraw.
import type { FleetMachine as Goat2FleetMachine, FleetSnapshot as Goat2FleetSnapshot, HostSample } from "@goat2/contracts-rs";
import type { EnvironmentId, HostStatusEntry, HostStatusMetrics } from "@goat/contracts";
import type { FleetMachine, FleetSnapshot } from "@goat/client-runtime/state/fleet";
import { UNKNOWN_FLEET_CONNECTION, type FleetConnection } from "@goat/client-runtime/state/fleet-connection";
import { fleetMachineHeat, NO_FLEET_HEAT, type FleetMachineHeat } from "@goat/client-runtime/state/fleet-heat";
import { recordHostSamples, type HostHistory } from "../../../components/fleet/fleetTelemetry";

export interface Goat2FleetView {
  readonly snapshot: FleetSnapshot;
  readonly connections: ReadonlyMap<string, FleetConnection>;
  readonly heat: ReadonlyMap<string, FleetMachineHeat>;
  /** This device (the machine whose host answered this client). */
  readonly currentMachineId: string | null;
  /** Each machine's last sample, by machine id, for the table and the console. */
  readonly samples: ReadonlyMap<string, HostSample>;
  /** The host's own record, by machine id (state, version, path). */
  readonly records: ReadonlyMap<string, Goat2FleetMachine>;
  /** The host turned the feed off after this snapshot: every machine is last known (the connection is still open). */
  readonly refused: boolean;
  /** Each machine's reading as v1's host entry (what heat and the Analysis sparklines read), by machine id. */
  readonly entries: ReadonlyMap<string, HostStatusEntry>;
  /** When this client received the snapshot (epoch ms). */
  readonly observedAt: number;
  /**
   * CPU / memory / load history per machine (v1 recordHostSamples: each new reading once, ten minutes), kept by the
   * adapter so it lasts while Fleet is open, across Table and Analysis (v1 keeps it across its console's collapse).
   */
  readonly history: HostHistory;
  /**
   * The host sends need-you counts (lane C's FleetMachine.work, R-C3). Until then attention is unknown and shown as a
   * dash, never as a measured 0.
   */
  readonly attentionKnown: boolean;
  /** Totals are complete only when every counted machine reports them (no partial sum shown as measured). */
  readonly runningKnown: boolean;
  /** Machines whose running count is known (the host's counters, else its sample's run count). */
  readonly runningKnownIds: ReadonlySet<string>;
  /** Machine designated as Home (runs scheduled routines), or null when the fleet is empty. */
  readonly homeMachineId: string | null;
  /** Display name of the Home machine, or null when the fleet is empty. */
  readonly homeMachineName: string | null;
  /** Relay bytes transferred today per machine id (0 when not reported by the host). */
  readonly relayBytesByMachine: ReadonlyMap<string, number>;
  /** Total relay bytes transferred today across the fleet (0 when not reported by the host). */
  readonly relayTotalBytesToday: number;
}

interface FleetSnapshotExtras {
  readonly homeMachineId?: unknown;
  readonly relayTotalBytesToday?: unknown;
  readonly relayBytesToday?: unknown;
}

interface FleetMachineExtras {
  readonly isHome?: unknown;
  readonly role?: unknown;
  readonly relayBytesToday?: unknown;
  readonly relayBytes?: unknown;
  readonly status?: {
    readonly isHome?: unknown;
    readonly role?: unknown;
    readonly relayBytesToday?: unknown;
    readonly relayBytes?: unknown;
  };
}

function readNonNegativeBytes(value: unknown): number | null {
  if (typeof value !== "number" || !Number.isFinite(value) || value < 0) return null;
  return Math.floor(value);
}

function readMachineRelayBytes(record: Goat2FleetMachine): number {
  const extras = record as unknown as FleetMachineExtras;
  return (
    readNonNegativeBytes(extras.relayBytesToday) ??
    readNonNegativeBytes(extras.relayBytes) ??
    readNonNegativeBytes(extras.status?.relayBytesToday) ??
    readNonNegativeBytes(extras.status?.relayBytes) ??
    0
  );
}

function isRecordMarkedHome(record: Goat2FleetMachine): boolean {
  const extras = record as unknown as FleetMachineExtras;
  return (
    extras.isHome === true ||
    extras.role === "home" ||
    extras.status?.isHome === true ||
    extras.status?.role === "home"
  );
}

/** Same reading: GOAT 2's HostSample has no time of its own, so a snapshot sent for a run-count change is not a new point. */
const sameReading = (a: HostSample, b: HostSample) =>
  a.cpuPercent === b.cpuPercent && a.memoryUsedBytes === b.memoryUsedBytes && a.memoryTotalBytes === b.memoryTotalBytes &&
  a.loadPerCore === b.loadPerCore && a.disk.availableBytes === b.disk.availableBytes && a.disk.totalBytes === b.disk.totalBytes;

/** v1 presentFleetConnection labels (client-runtime state/fleetConnection.ts:45-72); Paper M7 copy for the GOAT 2 states. */
const CONNECTED: FleetConnection = Object.freeze({ state: "connected", label: "Connected", reason: null });
const RECONNECTING: FleetConnection = Object.freeze({ state: "reconnecting", label: "Reconnecting", reason: null });
const LAST_KNOWN: FleetConnection = Object.freeze({ state: "offline", label: "Last known", reason: null });
const OFFLINE: FleetConnection = Object.freeze({ state: "offline", label: "Offline", reason: null });
const SWITCHED_OFF: FleetConnection = Object.freeze({ state: "offline", label: "Switched off", reason: null });
const UPDATE: FleetConnection = Object.freeze({ state: "attention", label: "Update available", reason: null });
const BLOCKED: FleetConnection = Object.freeze({ state: "attention", label: "Needs attention", reason: null });

/** The five machine states (lane C MachineState) as v1 connection states; a newer state reads as unknown. */
function connectionOf(record: Goat2FleetMachine, live: boolean, refused: boolean): FleetConnection {
  if (refused) return LAST_KNOWN;
  if (!live) return RECONNECTING;
  switch (record.status.state) {
    case "online": return CONNECTED;
    case "goat_off": return SWITCHED_OFF;
    case "offline": return OFFLINE;
    case "update_needed": return UPDATE;
    case "blocked": return BLOCKED;
    default: return UNKNOWN_FLEET_CONNECTION;
  }
}

/**
 * v1 HostStatusEntry metrics carrying only what Fleet's heat reads (fleetHeatSignals: CPU, load, memory; no quota in
 * GOAT 2's sample). Load per core is already divided, so cpuCount is 1.
 */
function entryOf(sample: HostSample | null | undefined, live: boolean, seenAt: number): HostStatusEntry | undefined {
  if (sample == null) return undefined;
  const metrics = {
    cpuUtilization: sample.cpuPercent / 100,
    loadAvg: sample.loadPerCore === null ? null : { oneMinute: sample.loadPerCore, fiveMinute: sample.loadPerCore, fifteenMinute: sample.loadPerCore },
    cpuCount: 1,
    availableMemoryBytes: sample.memoryTotalBytes - sample.memoryUsedBytes,
    totalMemoryBytes: sample.memoryTotalBytes,
    disk: { availableBytes: sample.disk.availableBytes, totalBytes: sample.disk.totalBytes },
    quotas: [],
    sampledAt: seenAt,
  } as unknown as HostStatusMetrics;
  return live
    ? ({ host: null, reachability: "ok", metrics } as HostStatusEntry)
    : ({ host: null, reachability: "unreachable", lastKnown: true, metrics } as HostStatusEntry);
}

function machineOf(record: Goat2FleetMachine): FleetMachine {
  const work = (record as { work?: { running: number; attention: number; agents: ReadonlyArray<{ instanceId: string; running: number; attention: number }> } }).work;
  const running = work?.running ?? record.sample?.admission.running ?? 0;
  return {
    id: record.status.machine.nodeId,
    label: record.status.machine.name,
    subtitle: null,
    viaLabel: null,
    kind: "environment",
    os: null,
    machineKind: null,
    environmentId: record.status.machine.nodeId as EnvironmentId,
    sshHost: null,
    reportedAliases: [],
    boat: null,
    answering: record.status.state === "online",
    running,
    attention: work?.attention ?? 0,
    reported: 0,
    agents: (work?.agents ?? []).map((agent) => ({ key: agent.instanceId, label: agent.instanceId, driver: null, running: agent.running, attention: agent.attention, reported: 0 })),
  };
}

/**
 * One view per (snapshot, live, refused); the previous heat tiers carry v1's hysteresis (a tier falls only once readings
 * clear its margin) and are kept per machine id across snapshots.
 */
export function createGoat2FleetAdapter(now: () => number = Date.now) {
  let lastInput: Goat2FleetSnapshot | null = null;
  let lastLive = false;
  let lastRefused = false;
  let lastView: Goat2FleetView | null = null;
  return (input: Goat2FleetSnapshot, connected: boolean, refused = false): Goat2FleetView => {
    const live = connected && !refused;
    if (lastView !== null && input === lastInput && live === lastLive && refused === lastRefused) return lastView;
    const seenAt = now();
    const machines: FleetMachine[] = [];
    const connections = new Map<string, FleetConnection>();
    const heat = new Map<string, FleetMachineHeat>();
    const samples = new Map<string, HostSample>();
    const records = new Map<string, Goat2FleetMachine>();
    const entries = new Map<string, HostStatusEntry>();
    const relayBytesByMachine = new Map<string, number>();
    let running = 0;
    let attention = 0;
    let answering = 0;
    let relaySum = 0;
    let markedHomeId: string | null = null;
    const runningKnownIds = new Set<string>();
    let allRunningKnown = true;
    let allAttentionKnown = true;
    for (const record of input.machines) {
      const machine = machineOf(record);
      machines.push(machine);
      records.set(machine.id, record);
      connections.set(machine.id, connectionOf(record, live, refused));
      const relayBytes = readMachineRelayBytes(record);
      relayBytesByMachine.set(machine.id, relayBytes);
      relaySum += relayBytes;
      if (markedHomeId === null && isRecordMarkedHome(record)) {
        markedHomeId = machine.id;
      }
      if (record.sample != null) samples.set(machine.id, record.sample);
      const previous = lastView?.heat.get(machine.id);
      // A new snapshot is a new reading; a same snapshot seen again (reconnect) keeps its entry and time.
      const before = lastView?.records.get(machine.id)?.sample;
      const entry = input === lastInput || (before != null && record.sample != null && sameReading(before, record.sample))
        ? lastView?.entries.get(machine.id) : undefined;
      const reading = entry === undefined ? entryOf(record.sample, true, seenAt) : entry;
      if (reading !== undefined) entries.set(machine.id, reading);
      heat.set(machine.id, record.sample == null || reading === undefined ? NO_FLEET_HEAT
        : fleetMachineHeat(live ? reading : ({ ...reading, reachability: "unreachable", lastKnown: true } as HostStatusEntry), previous?.tier));
      if (machine.answering) {
        answering += 1;
        running += machine.running;
        attention += machine.attention;
        const hasWork = (record as { work?: unknown }).work !== undefined;
        if (hasWork || record.sample != null) runningKnownIds.add(machine.id); else allRunningKnown = false;
        if (!hasWork) allAttentionKnown = false;
      } else if ((record as { work?: unknown }).work !== undefined || record.sample != null) {
        runningKnownIds.add(machine.id);
      }
    }
    const reads = [...entries].map(([id, entry]) => ({ environmentId: id as EnvironmentId, hosts: [entry] }));
    const currentMachineId = machines[0]?.id ?? null;
    const snapshotExtras = input as unknown as FleetSnapshotExtras;
    const explicitHomeId =
      typeof snapshotExtras.homeMachineId === "string" &&
      machines.some((m) => m.id === snapshotExtras.homeMachineId)
        ? snapshotExtras.homeMachineId
        : null;
    const homeMachineId = explicitHomeId ?? markedHomeId ?? currentMachineId;
    const homeMachineName =
      homeMachineId === null
        ? null
        : (machines.find((m) => m.id === homeMachineId)?.label ?? null);
    const relayTotalBytesToday =
      readNonNegativeBytes(snapshotExtras.relayTotalBytesToday) ??
      readNonNegativeBytes(snapshotExtras.relayBytesToday) ??
      relaySum;
    const view: Goat2FleetView = {
      snapshot: {
        machines,
        threads: [],
        totals: { running, attention, reported: 0, machines: answering },
        hiddenCloudAliases: [],
        hiddenRoutes: [],
        idleCloudMachines: [],
      },
      connections,
      heat,
      // Stage A: the fleet is this device alone (R-D brings the others).
      currentMachineId,
      samples,
      records,
      refused,
      entries,
      observedAt: input === lastInput && lastView !== null ? lastView.observedAt : seenAt,
      history: recordHostSamples(lastView?.history ?? new Map(), reads, seenAt),
      // Every machine in the totals must report: a machine without counts would make the sum partial.
      attentionKnown: answering > 0 && allAttentionKnown,
      runningKnown: answering > 0 && allRunningKnown,
      runningKnownIds,
      homeMachineId,
      homeMachineName,
      relayBytesByMachine,
      relayTotalBytesToday,
    };
    lastInput = input;
    lastLive = live;
    lastRefused = refused;
    lastView = view;
    return view;
  };
}
