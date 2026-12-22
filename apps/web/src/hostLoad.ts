// Host load for the person (P1-03.7 (c), upstream t3code 70709c4d4d #44713 web part and 9f887c5a39 #44714, MIT;
// GOAT 1 916b5ccc1b2 has no sidebar or thread-details equivalent, its pressure reading is fleetTelemetry.ts:592-610).
// Everything comes from the fleet feed the host already sends (subscribe_fleet: each machine's HostSample with its
// HostPressure and disk), this machine being the entry findLocalFleetMachine picks (no path and no lastSeenAt, crates/goat2-fleet/src/lib.rs:120).
// Only critical pressure earns a warning: a machine that is merely busy is working as intended (upstream).
import type { FleetSnapshot, HostAgentLoad, HostFolderNotResponding, HostOffloadRecommendation, HostSample } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { findLocalFleetMachine } from "./fleet/localMachine.ts";
import { machineOnline } from "./fleet/machineState.ts";
import { useOptionalHostClient } from "./host/HostProvider";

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
  /** The agents using most there, heaviest first; empty from a host that does not measure them. */
  readonly topAgents: ReadonlyArray<HostAgentLoad>;
  /** Where one of them could move, or that none can; null from a host that does not plan. */
  readonly offloadPlan: HostOffloadRecommendation | null;
};

/** A machine's current sample: online and fresh (a cached or offline reading is stale, not a current warning). */
function liveSample(machine: FleetSnapshot["machines"][number]): HostSample | null {
  if (!machineOnline(machine.status) || machine.cached === true) return null;
  return machine.sample ?? null;
}

/** Machines whose memory, disk or CPU is critical right now; none while the connection to the host is down. */
export function strainedMachines(snapshot: FleetSnapshot | null, connected: boolean): ReadonlyArray<StrainedMachine> {
  if (!connected || snapshot === null) return [];
  const here = findLocalFleetMachine(snapshot);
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
      local: machine === here,
      kinds,
      diskFreeBytes: sample.disk.availableBytes,
      folders,
      topAgents: sample.topAgents ?? [],
      offloadPlan: sample.offloadPlan ?? null,
    }];
  });
}

/** The live sample of the machine a thread runs on: this machine (findLocalFleetMachine) when `nodeId` is null. A
 * remote machine whose route Pen has not named also has no path, so a missing path alone does not mean this machine. */
export function machineSample(snapshot: FleetSnapshot | null, connected: boolean, nodeId: string | null): HostSample | null {
  if (!connected || snapshot === null) return null;
  const machine =
    nodeId === null
      ? findLocalFleetMachine(snapshot)
      : snapshot.machines.find((entry) => entry.status.machine.nodeId === nodeId);
  return machine ? liveSample(machine) : null;
}

const noSubscribe = () => () => {};

type FleetFeedLike = { readonly snapshot: FleetSnapshot | null; readonly unavailable?: string | null };

/**
 * The latest fleet feed per client and whether it is current. The client keeps its last snapshot through a dropped
 * connection and replays it (and repeats it with a refusal); a reading from before the drop is stale (review P2), so
 * every drop starts a new generation and only a snapshot the host sent on the open connection belongs to it.
 * A feed replayed to a new watcher was received at an unknown time, so it counts as current only when it is the feed
 * this module already holds as current; otherwise the next snapshot from the host makes the reading current.
 */
type FleetState = {
  generation: number;
  feed: FleetFeedLike | null;
  feedGeneration: number;
  watchingConnection: boolean;
  /** The mounted views' notify callbacks: a drop hides the reading even when the connection state looks unchanged. */
  readonly notifiers: Set<() => void>;
};
const fleetStates = new WeakMap<object, FleetState>();
/** One subscribe function per client, so React keeps one subscription across renders. */
const fleetSubscribers = new WeakMap<object, (notify: () => void) => () => void>();

type FleetClient = {
  watchFleet: (cb: (feed: FleetFeedLike) => void) => () => void;
  getSnapshot?: () => { readonly connection: string };
  subscribeConnection?: (cb: () => void) => () => void;
};

function connectionOpen(client: FleetClient): boolean {
  return typeof client.getSnapshot === "function" && client.getSnapshot().connection === "open";
}

function fleetState(client: FleetClient): FleetState {
  let state = fleetStates.get(client);
  if (!state) {
    state = { generation: 0, feed: null, feedGeneration: -1, watchingConnection: false, notifiers: new Set() };
    fleetStates.set(client, state);
  }
  return state;
}

/** The fleet snapshot sent on the current connection, or null (none yet, or only one from before a drop). */
function currentFleet(client: FleetClient): FleetSnapshot | null {
  const state = fleetStates.get(client);
  if (!state || state.feed === null || state.feedGeneration !== state.generation) return null;
  return state.feed.snapshot;
}

function fleetSubscribe(client: FleetClient): (notify: () => void) => () => void {
  let subscribe = fleetSubscribers.get(client);
  if (!subscribe) {
    subscribe = (notify) => {
      const state = fleetState(client);
      if (!state.watchingConnection && typeof client.subscribeConnection === "function") {
        // Kept for the client's life: a drop while no view is mounted still makes the kept snapshot stale.
        state.watchingConnection = true;
        client.subscribeConnection(() => {
          if (connectionOpen(client)) return;
          state.generation += 1;
          // A drop and reconnect within one batched client update leaves "connected" unchanged; tell the views.
          for (const notifyView of state.notifiers) notifyView();
        });
      }
      state.notifiers.add(notify);
      let replaying = true;
      const stop = client.watchFleet((feed) => {
        // A replay of the feed already held changes nothing; a new snapshot on the open connection is current; a
        // refusal, a feed while the connection is down, or another feed replayed to this new watcher is not.
        if (feed !== state.feed) {
          const fresh =
            !replaying && (feed.unavailable ?? null) === null && feed.snapshot !== null && connectionOpen(client);
          if (fresh) state.feedGeneration = state.generation;
          else if (replaying) state.feedGeneration = -1;
          state.feed = feed;
        }
        notify();
      });
      replaying = false;
      return () => {
        state.notifiers.delete(notify);
        stop();
      };
    };
    fleetSubscribers.set(client, subscribe);
  }
  return subscribe;
}

/**
 * The fleet snapshot sent on the current connection and whether that connection is open, watched while the caller is
 * mounted. After a reconnect the snapshot is null until the host sends a new one.
 */
export function useFleetLoad(enabled = true): { readonly snapshot: FleetSnapshot | null; readonly connected: boolean } {
  const client = useOptionalHostClient();
  // enabled=false holds no fleet watch (a bot chat with no remote machine reads none).
  const watchable = enabled && client !== null && typeof client.watchFleet === "function";
  const snapshot = useSyncExternalStore(
    watchable ? fleetSubscribe(client) : noSubscribe,
    () => (watchable ? currentFleet(client) : null),
    () => null,
  );
  const connected = useSyncExternalStore(
    client && typeof client.subscribe === "function" ? client.subscribe : noSubscribe,
    () => (client && typeof client.getSnapshot === "function" ? client.getSnapshot().connection === "open" : false),
    () => false,
  );
  return { snapshot, connected };
}
