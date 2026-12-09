// GOAT 2 fleet feed -> the shapes Fleet components draw. The host sends whole machine records with its own counters
// (no thread walk in the client), so this is one pass over machines, cached by the snapshot's identity: an unchanged
// snapshot returns the same objects and the memoized graph does not redraw.
import type {
  FleetMachine as Goat2FleetMachine,
  FleetSnapshot as Goat2FleetSnapshot,
  HostSample,
  ServerProviderEntry,
} from "@goat2/contracts-rs";
import { ProviderDriverKind, ProviderInstanceId, type EnvironmentId, type HostStatusEntry, type HostStatusMetrics } from "@goat/contracts";
import type { FleetAgent, FleetMachine, FleetSnapshot } from "@goat/client-runtime/state/fleet";
import { resolveProviderInstanceDisplayName } from "@goat/client-runtime/state/provider-instance-display";
import { UNKNOWN_FLEET_CONNECTION, type FleetConnection } from "@goat/client-runtime/state/fleet-connection";
import { fleetMachineHeat, NO_FLEET_HEAT, type FleetMachineHeat } from "@goat/client-runtime/state/fleet-heat";
import {
  readHostControlPlaneMetadata,
  readHostDrainStates,
  readHostHomeMetadata,
  readHostRelayMetadata,
  type HostControlPlaneMetadata,
  type HostDrainState,
  type HostRelayMetadata,
} from "../../../../fleet/fleetControlMeta.ts";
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
  readonly identityBlockedIds: ReadonlySet<string>;
  /** The host turned the feed off after this snapshot: every machine is last known (the connection is still open). */
  readonly refused: boolean;
  /** Each machine's reading as a host status entry (for heat and Analysis sparklines), by machine id. */
  readonly entries: ReadonlyMap<string, HostStatusEntry>;
  /** When this client received the snapshot (epoch ms). */
  readonly observedAt: number;
  /** CPU / memory / load history per machine, kept by the adapter across Table and Analysis switches. */
  readonly history: HostHistory;
  /** True only when every counted machine reports attention counts (otherwise shown as a dash, never 0). */
  readonly attentionKnown: boolean;
  /** Totals are complete only when every counted machine reports them (no partial sum shown as measured). */
  readonly runningKnown: boolean;
  /** Machines whose running count is known (the host's counters, else its sample's run count). */
  readonly runningKnownIds: ReadonlySet<string>;
  /** Host-reported Home machine node id (runs scheduled routines), or null when not reported by the host. */
  readonly homeMachineId: string | null;
  /** Host-reported Home machine display name, or null when not reported by the host. */
  readonly homeMachineName: string | null;
  /** Host-reported relay bytes transferred today per machine id (only populated for machines reporting bytes). */
  readonly relayBytesByMachine: ReadonlyMap<string, number>;
  /** Host-reported total relay bytes transferred today across the fleet, or null when not reported. */
  readonly relayTotalBytesToday: number | null;
  readonly relay: HostRelayMetadata | null;
  /** Host-reported drain/cordon state per machine id (only populated for machines reporting a drain state). */
  readonly drainStates: ReadonlyMap<string, HostDrainState>;
  /** Host-reported Raft / control-plane health metadata, or null when not reported. */
  readonly controlPlane: HostControlPlaneMetadata | null;
}

const EMPTY_RELAY_MAP: ReadonlyMap<string, number> = new Map();
const EMPTY_DRAIN_MAP: ReadonlyMap<string, HostDrainState> = new Map();

/** Same reading: HostSample has no timestamp of its own, so a snapshot sent for a run-count change is not a new point. */
const sameReading = (a: HostSample, b: HostSample) =>
  a.cpuPercent === b.cpuPercent &&
  a.memoryUsedBytes === b.memoryUsedBytes &&
  a.memoryTotalBytes === b.memoryTotalBytes &&
  a.loadPerCore === b.loadPerCore &&
  a.disk.availableBytes === b.disk.availableBytes &&
  a.disk.totalBytes === b.disk.totalBytes;

const CONNECTED: FleetConnection = Object.freeze({ state: "connected", label: "Connected", reason: null });
const RECONNECTING: FleetConnection = Object.freeze({ state: "reconnecting", label: "Reconnecting", reason: null });
const LAST_KNOWN: FleetConnection = Object.freeze({ state: "offline", label: "Last known", reason: null });
const OFFLINE: FleetConnection = Object.freeze({ state: "offline", label: "Offline", reason: null });
const SWITCHED_OFF: FleetConnection = Object.freeze({ state: "offline", label: "Switched off", reason: null });
const UPDATE: FleetConnection = Object.freeze({ state: "attention", label: "Update available", reason: null });
const BLOCKED: FleetConnection = Object.freeze({ state: "attention", label: "Needs attention", reason: null });

/**
 * The state Fleet shows for a machine. A machine switched Off here (`enabled === false`) still arrives as `online`
 * when Pen sees it (the host's state is presence, pen_links/fleet_rows.rs), but this host keeps no link to it and
 * probes nothing (#4778): it reads as switched off. A host without the switch (`enabled` absent) keeps its state.
 */
export type FleetMachineState = Goat2FleetMachine["status"]["state"] | "switched_off";
export function fleetMachineState(status: Goat2FleetMachine["status"]): FleetMachineState;
export function fleetMachineState(status: Goat2FleetMachine["status"] | undefined): FleetMachineState | undefined;
export function fleetMachineState(status: Goat2FleetMachine["status"] | undefined): FleetMachineState | undefined {
  if (status === undefined) return undefined;
  return status.enabled === false ? "switched_off" : status.state;
}

/** Switched off: its sample and work are from before the switch, so Fleet counts and draws none of them. */
const switchedOff = (record: Goat2FleetMachine) => record.status.enabled === false;

function connectionOf(record: Goat2FleetMachine, live: boolean, refused: boolean): FleetConnection {
  if (refused) return LAST_KNOWN;
  if (!live) return RECONNECTING;
  if (switchedOff(record)) return SWITCHED_OFF;
  switch (record.status.state) {
    case "online":
      return CONNECTED;
    case "goat_off":
      return SWITCHED_OFF;
    case "offline":
      return OFFLINE;
    case "update_needed":
      return UPDATE;
    case "blocked":
      return BLOCKED;
    default:
      return UNKNOWN_FLEET_CONNECTION;
  }
}

function entryOf(sample: HostSample | null | undefined, live: boolean, seenAt: number): HostStatusEntry | undefined {
  if (sample == null) return undefined;
  const metrics = {
    cpuUtilization: sample.cpuPercent / 100,
    loadAvg:
      sample.loadPerCore === null
        ? null
        : { oneMinute: sample.loadPerCore, fiveMinute: sample.loadPerCore, fifteenMinute: sample.loadPerCore },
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

type AgentIdentity = Pick<FleetAgent, "label" | "driver">;

/**
 * Instance id -> display name and driver, from the host's providers feed (FleetMachineWork: "labels supplied by the
 * providers feed", crates/goat2-contracts/src/machine.rs). v1 buildFleet's provider lookup (fleetPage.ts:282-289): an
 * instance the list does not name keeps its id as label and no driver, which the graph draws as "?".
 */
function providerLookup(providers: ReadonlyArray<ServerProviderEntry> | null): ReadonlyMap<string, AgentIdentity> {
  const byId = new Map<string, AgentIdentity>();
  for (const provider of providers ?? []) {
    const driver = ProviderDriverKind.make(provider.driver);
    const instanceId = ProviderInstanceId.make(provider.instanceId);
    byId.set(provider.instanceId, {
      label: resolveProviderInstanceDisplayName({ instanceId, driver, displayName: provider.displayName }),
      driver,
    });
  }
  return byId;
}

/**
 * A machine the host reaches through the relay says so under its name, as GOAT 1 names a machine it reaches through
 * Pen ("via Pen", fleet.ts:572-573, fleetMachineDescription.ts:63 @ 916b5ccc1b2). A direct link says nothing there,
 * as in GOAT 1; the Machines table names both.
 */
function machineOf(
  record: Goat2FleetMachine,
  providers: ReadonlyMap<string, AgentIdentity>,
  viaRelayLabel: string,
): FleetMachine {
  const off = switchedOff(record);
  const work = off
    ? undefined
    : (
        record as {
          work?: {
            running: number;
            attention: number;
            agents: ReadonlyArray<{ instanceId: string; running: number; attention: number }>;
          };
        }
      ).work;
  const running = work?.running ?? (off ? undefined : record.sample?.admission.running) ?? 0;
  return {
    id: record.status.machine.nodeId,
    label: record.status.machine.name,
    subtitle: record.status.path === "relay" ? viaRelayLabel : null,
    viaLabel: null,
    kind: "environment",
    os: null,
    machineKind: null,
    environmentId: record.status.machine.nodeId as EnvironmentId,
    sshHost: null,
    reportedAliases: [],
    boat: null,
    answering: !off && record.status.state === "online",
    running,
    attention: work?.attention ?? 0,
    reported: 0,
    // v1 rule (fleet.ts:617-690): one node per provider instance with counted threads; a ready provider without
    // work gets none. The host sends exactly those rows.
    agents: (work?.agents ?? []).map((agent) => ({
      key: agent.instanceId,
      label: providers.get(agent.instanceId)?.label ?? agent.instanceId,
      driver: providers.get(agent.instanceId)?.driver ?? null,
      running: agent.running,
      attention: agent.attention,
      reported: 0,
    })),
  };
}

/**
 * One view per (snapshot, live, refused, providers); the previous heat tiers carry hysteresis across snapshots.
 */
export function createGoat2FleetAdapter(now: () => number = Date.now) {
  let lastInput: Goat2FleetSnapshot | null = null;
  let lastLive = false;
  let lastRefused = false;
  let lastProviders: ReadonlyArray<ServerProviderEntry> | null = null;
  let lastViaRelay = "";
  let lastView: Goat2FleetView | null = null;
  return (
    input: Goat2FleetSnapshot,
    connected: boolean,
    refused = false,
    providerEntries: ReadonlyArray<ServerProviderEntry> | null = null,
    viaRelayLabel = "via relay",
  ): Goat2FleetView => {
    const live = connected && !refused;
    if (
      lastView !== null &&
      input === lastInput &&
      live === lastLive &&
      refused === lastRefused &&
      providerEntries === lastProviders &&
      viaRelayLabel === lastViaRelay
    )
      return lastView;
    const seenAt = now();
    const providers = providerLookup(providerEntries);
    const machines: FleetMachine[] = [];
    const connections = new Map<string, FleetConnection>();
    const heat = new Map<string, FleetMachineHeat>();
    const samples = new Map<string, HostSample>();
    const records = new Map<string, Goat2FleetMachine>();
    const entries = new Map<string, HostStatusEntry>();
    let running = 0;
    let attention = 0;
    let answering = 0;
    const runningKnownIds = new Set<string>();
    let allRunningKnown = true;
    let allAttentionKnown = true;
    for (const record of input.machines) {
      const machine = machineOf(record, providers, viaRelayLabel);
      machines.push(machine);
      records.set(machine.id, record);
      connections.set(machine.id, connectionOf(record, live, refused));
      if (switchedOff(record)) {
        heat.set(machine.id, NO_FLEET_HEAT);
        continue;
      }
      if (record.sample != null) samples.set(machine.id, record.sample);
      const previous = lastView?.heat.get(machine.id);
      const before = lastView?.records.get(machine.id)?.sample;
      const entry =
        input === lastInput || (before != null && record.sample != null && sameReading(before, record.sample))
          ? lastView?.entries.get(machine.id)
          : undefined;
      const reading = entry === undefined ? entryOf(record.sample, true, seenAt) : entry;
      if (reading !== undefined) entries.set(machine.id, reading);
      heat.set(
        machine.id,
        record.sample == null || reading === undefined
          ? NO_FLEET_HEAT
          : fleetMachineHeat(
              live ? reading : ({ ...reading, reachability: "unreachable", lastKnown: true } as HostStatusEntry),
              previous?.tier,
            ),
      );
      if (machine.answering) {
        answering += 1;
        running += machine.running;
        attention += machine.attention;
        const hasWork = (record as { work?: unknown }).work !== undefined;
        if (hasWork || record.sample != null) runningKnownIds.add(machine.id);
        else allRunningKnown = false;
        if (!hasWork) allAttentionKnown = false;
      } else if ((record as { work?: unknown }).work !== undefined || record.sample != null) {
        runningKnownIds.add(machine.id);
      }
    }
    const reads = [...entries].map(([id, entry]) => ({ environmentId: id as EnvironmentId, hosts: [entry] }));
    const currentMachineId = machines[0]?.id ?? null;
    const home = readHostHomeMetadata(input);
    const relay = readHostRelayMetadata(input);
    const drainStates = readHostDrainStates(input);
    const controlPlane = readHostControlPlaneMetadata(input);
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
      currentMachineId,
      samples,
      records,
      identityBlockedIds: new Set((input.alerts ?? []).filter((a) => a.kind === "identity").map((a) => a.machine.nodeId)),
      refused,
      entries,
      observedAt: input === lastInput && lastView !== null ? lastView.observedAt : seenAt,
      history: recordHostSamples(lastView?.history ?? new Map(), reads, seenAt),
      attentionKnown: answering > 0 && allAttentionKnown,
      runningKnown: answering > 0 && allRunningKnown,
      runningKnownIds,
      homeMachineId: home?.nodeId ?? null,
      homeMachineName: home?.name ?? null,
      relayBytesByMachine: relay?.perMachineBytes ?? EMPTY_RELAY_MAP,
      relayTotalBytesToday: relay?.bytesToday ?? null,
      relay,
      drainStates: drainStates.size > 0 ? drainStates : EMPTY_DRAIN_MAP,
      controlPlane,
    };
    lastInput = input;
    lastLive = live;
    lastRefused = refused;
    lastProviders = providerEntries;
    lastViaRelay = viaRelayLabel;
    lastView = view;
    return view;
  };
}
