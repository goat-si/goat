// Host load for the person (P1-03.7 (c), upstream t3code 70709c4d4d #44713 web part and 9f887c5a39 #44714, MIT;
// GOAT 1 916b5ccc1b2 has no sidebar or thread-details equivalent, its pressure reading is fleetTelemetry.ts:592-610).
// Everything comes from the fleet feed the host already sends (subscribe_fleet: each machine's HostSample with its
// HostPressure and disk), this machine being the entry reached with no path (crates/goat2-fleet/src/lib.rs:116).
// Only critical pressure earns a warning: a machine that is merely busy is working as intended (upstream).
import type { FleetSnapshot, HostFolderNotResponding, HostSample } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../host/HostProvider";

/** What slows agents down; overload covers CPU, load and the server's own stalls (upstream groups CPU with io).
 * "folders": workspace folders whose disk checks do not answer (P0 2026-12-05; on a Mac usually a privacy prompt). */
export type StrainKind = "memory" | "disk" | "cpu" | "folders";
export type LoadTone = "critical" | "elevated" | null;

const KIND_ORDER: ReadonlyArray<StrainKind> = ["memory", "disk", "cpu"];

function kindOf(signal: string): StrainKind | null {
  if (signal === "memory") return "memory";
  if (signal === "disk") return "disk";
  if (signal === "cpu" || signal === "load" || signal === "event_loop") return "cpu";
  return null;
}

/** The worse of two levels; "warning" is the disk feed's name for elevated. */
function worse(a: LoadTone, level: string): LoadTone {
  if (a === "critical" || level === "critical") return "critical";
  if (a === "elevated" || level === "elevated" || level === "warning") return "elevated";
  return null;
}

/** How hard one kind of resource is pressed on a machine, from its pressure reasons (and the disk level). */
export function kindTone(sample: HostSample, kind: StrainKind): LoadTone {
  let tone: LoadTone = null;
  for (const reason of sample.pressure.reasons) {
    if (kindOf(reason.signal) === kind) tone = worse(tone, reason.level);
  }
  if (kind === "disk") tone = worse(tone, sample.disk.level);
  return tone;
}

/** The kinds pressed critically, in a fixed order. */
export function criticalKinds(sample: HostSample): ReadonlyArray<StrainKind> {
  return KIND_ORDER.filter((kind) => kindTone(sample, kind) === "critical");
}

export type StrainedMachine = {
  readonly nodeId: string;
  readonly name: string;
  readonly local: boolean;
  readonly kinds: ReadonlyArray<StrainKind>;
  readonly diskFreeBytes: number;
  /** The machine's folders that do not answer, with the host's hint for each. */
  readonly folders: ReadonlyArray<HostFolderNotResponding>;
};

/** A machine's current sample: online and fresh (a cached or offline reading is stale, not a current warning). */
function liveSample(machine: FleetSnapshot["machines"][number]): HostSample | null {
  if (machine.status.state !== "online" || machine.cached === true) return null;
  return machine.sample ?? null;
}

/** Machines whose memory, disk or CPU is critical right now; none while the connection to the host is down. */
export function strainedMachines(snapshot: FleetSnapshot | null, connected: boolean): ReadonlyArray<StrainedMachine> {
  if (!connected || snapshot === null) return [];
  return snapshot.machines.flatMap((machine): ReadonlyArray<StrainedMachine> => {
    const sample = liveSample(machine);
    if (sample === null) return [];
    const folders = sample.foldersNotResponding ?? [];
    const kinds: ReadonlyArray<StrainKind> = [...criticalKinds(sample), ...(folders.length > 0 ? (["folders"] as const) : [])];
    if (kinds.length === 0) return [];
    const ref = machine.status.machine;
    return [{
      nodeId: ref.nodeId,
      name: ref.name.trim() || ref.nodeId,
      local: machine.status.path == null,
      kinds,
      diskFreeBytes: sample.disk.availableBytes,
      folders,
    }];
  });
}

/** The live sample of the machine a thread runs on: this machine (no path) when `nodeId` is null. */
export function machineSample(snapshot: FleetSnapshot | null, connected: boolean, nodeId: string | null): HostSample | null {
  if (!connected || snapshot === null) return null;
  const machine = snapshot.machines.find((entry) =>
    nodeId === null ? entry.status.path == null : entry.status.machine.nodeId === nodeId,
  );
  return machine ? liveSample(machine) : null;
}

const noSubscribe = () => () => {};

/** The latest fleet snapshot per client, kept by its watcher (the client replays its feed to a new watcher). */
const latestFleet = new WeakMap<object, FleetSnapshot | null>();
/** One subscribe function per client, so React keeps one subscription across renders. */
const fleetSubscribers = new WeakMap<object, (notify: () => void) => () => void>();

type FleetClient = { watchFleet: (cb: (feed: { readonly snapshot: FleetSnapshot | null }) => void) => () => void };

function fleetSubscribe(client: FleetClient): (notify: () => void) => () => void {
  let subscribe = fleetSubscribers.get(client);
  if (!subscribe) {
    subscribe = (notify) =>
      client.watchFleet((feed) => {
        latestFleet.set(client, feed.snapshot);
        notify();
      });
    fleetSubscribers.set(client, subscribe);
  }
  return subscribe;
}

/** The fleet snapshot and whether the host connection is open, watched while the caller is mounted. */
export function useFleetLoad(): { readonly snapshot: FleetSnapshot | null; readonly connected: boolean } {
  const client = useOptionalHostClient();
  const watchable = client !== null && typeof client.watchFleet === "function";
  const snapshot = useSyncExternalStore(
    watchable ? fleetSubscribe(client) : noSubscribe,
    () => (client ? (latestFleet.get(client) ?? null) : null),
    () => null,
  );
  const connected = useSyncExternalStore(
    client && typeof client.subscribe === "function" ? client.subscribe : noSubscribe,
    () => (client && typeof client.getSnapshot === "function" ? client.getSnapshot().connection === "open" : false),
    () => false,
  );
  return { snapshot, connected };
}
