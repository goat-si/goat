// New Thread on a machine of the paired host's fleet (owner P0 2026-12-12). A phone paired to one home host already
// follows that host's whole Pen 2 fleet (FleetInterestSession, @goat2/client/fleet-interest), and the host relays a new
// thread's options and start to any of those machines (get_machine_new_thread_options and start_thread with machine,
// both allowed on the phone socket). These helpers turn the fleet the phone already holds into the New Thread machine
// list and keep each fleet machine's options while New Thread shows it. Reading the snapshots sends nothing: the
// fleet subscription runs per session whatever this screen does (PERF fleet, connection/fleet-perf.test.tsx).
import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import { fleetMachineState } from "@goat2/client";
import type { EnvironmentProject } from "@goat2/client-runtime/state/shell";
import type { EnvironmentId, ServerConfig, ServerProvider } from "@goat2/contracts";
import { useSyncExternalStore } from "react";

import { parseRemoteMachineKey, remoteMachineKey } from "../../lib/fleetMachineKey";

type FleetMachine = MobileFleetSnapshot["machines"][number];

/** online: picking it wakes an idle link and loads its options; connecting: its link is being dialled. */
export type NewTaskFleetMachineStatus =
  | "online"
  | "connecting"
  | "offline"
  | "switched_off"
  | "update_needed";

export interface NewTaskFleetMachine {
  /** The fleet machine's key (threadMachine.remoteMachineKey): its transport and its node. */
  readonly environmentId: EnvironmentId;
  /** The paired machine whose socket relays this one. */
  readonly transportEnvironmentId: EnvironmentId;
  readonly machine: { readonly nodeId: string; readonly name: string };
  readonly label: string;
  readonly status: NewTaskFleetMachineStatus;
}

/** Whether a new thread can be started there now (the host refuses an offline or switched-off machine). */
export function newTaskFleetMachineSelectable(status: NewTaskFleetMachineStatus): boolean {
  return status === "online" || status === "connecting";
}

export function newTaskFleetMachineStatus(machine: FleetMachine): NewTaskFleetMachineStatus {
  const state = fleetMachineState(machine.status);
  if (state === "switched_off" || state === "goat_off") return "switched_off";
  if (state === "update_needed") return "update_needed";
  if (state !== "online") return "offline";
  // A last-known record is reachable once its link is up. An idle link stays pickable: the pick wakes it (#5517
  // Bug 3, the desktop picker's rule since #5528); a link still being dialled reads as connecting.
  const phase = machine.status.link?.phase;
  if (machine.cached === true && phase !== "idle" && phase !== "connected") return "connecting";
  return "online";
}

/**
 * The fleet machines New Thread lists after the paired ones: every machine a connected paired host relays, once by
 * node id. A machine the phone is also paired with directly stays its paired row (its id is its node id: GOAT 2 hosts
 * name their environment by node id, as FleetInterestSession's localNodeId). When two paired hosts relay the same
 * machine, the preferred transport's row wins, else the first.
 */
export function listNewTaskFleetMachines(input: {
  readonly snapshots: ReadonlyArray<MobileFleetSnapshot>;
  readonly connectedTransportIds: ReadonlySet<string>;
  readonly pairedEnvironmentIds: ReadonlySet<string>;
  readonly preferredTransportId: EnvironmentId | null;
}): ReadonlyArray<NewTaskFleetMachine> {
  const ordered = [...input.snapshots].sort(
    (a, b) =>
      Number(b.environmentId === input.preferredTransportId) -
      Number(a.environmentId === input.preferredTransportId),
  );
  const byNode = new Map<string, NewTaskFleetMachine>();
  for (const snapshot of ordered) {
    if (!input.connectedTransportIds.has(snapshot.environmentId)) continue;
    const transportEnvironmentId = snapshot.environmentId as EnvironmentId;
    for (const machine of snapshot.machines) {
      const { nodeId, name } = machine.status.machine;
      if (nodeId === snapshot.localNodeId || machine.status.hidden === true) continue;
      if (input.pairedEnvironmentIds.has(nodeId) || byNode.has(nodeId)) continue;
      const label = name.trim() || nodeId;
      byNode.set(nodeId, {
        environmentId: remoteMachineKey(transportEnvironmentId, nodeId),
        transportEnvironmentId,
        machine: { nodeId, name: label },
        label,
        status: newTaskFleetMachineStatus(machine),
      });
    }
  }
  return [...byNode.values()].sort(
    (a, b) =>
      Number(newTaskFleetMachineSelectable(b.status)) -
        Number(newTaskFleetMachineSelectable(a.status)) || a.label.localeCompare(b.label),
  );
}

/** A fleet machine's new thread options as New Thread uses them (projects keyed by the machine's key). */
export interface NewTaskFleetMachineOptions {
  readonly projects: ReadonlyArray<EnvironmentProject>;
  readonly providers: ReadonlyArray<ServerProvider>;
  readonly addProject: boolean;
}

const optionsByMachine = new Map<string, NewTaskFleetMachineOptions>();
const listeners = new Set<() => void>();
let optionsSnapshot: ReadonlyMap<string, NewTaskFleetMachineOptions> = new Map();

function publishOptions() {
  optionsSnapshot = new Map(optionsByMachine);
  for (const listener of listeners) listener();
}

/** Fleet machines New Thread opened lately keep their options (one entry each), so a draft stacked under another keeps
 * its machine's projects; the oldest go past MAX_KEPT_FLEET_MACHINES. */
const MAX_KEPT_FLEET_MACHINES = 8;

export function setNewTaskFleetMachineOptions(
  environmentId: EnvironmentId,
  options: NewTaskFleetMachineOptions,
): void {
  optionsByMachine.delete(String(environmentId));
  optionsByMachine.set(String(environmentId), options);
  for (const key of optionsByMachine.keys()) {
    if (optionsByMachine.size <= MAX_KEPT_FLEET_MACHINES) break;
    optionsByMachine.delete(key);
  }
  publishOptions();
}

export function clearNewTaskFleetMachineOptions(): void {
  if (optionsByMachine.size === 0) return;
  optionsByMachine.clear();
  publishOptions();
}

export function getNewTaskFleetMachineOptions(): ReadonlyMap<string, NewTaskFleetMachineOptions> {
  return optionsSnapshot;
}

function subscribeNewTaskFleetMachineOptions(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

export function useNewTaskFleetMachineOptions(): ReadonlyMap<string, NewTaskFleetMachineOptions> {
  return useSyncExternalStore(
    subscribeNewTaskFleetMachineOptions,
    getNewTaskFleetMachineOptions,
    getNewTaskFleetMachineOptions,
  );
}

/** Every loaded fleet machine's projects, for the lists that hold the paired machines' projects. */
export function newTaskFleetMachineProjects(
  options: ReadonlyMap<string, NewTaskFleetMachineOptions>,
): ReadonlyArray<EnvironmentProject> {
  const projects: EnvironmentProject[] = [];
  for (const entry of options.values()) projects.push(...entry.projects);
  return projects;
}

/** The machine's projects under its key, so a project there never shares a key with one of the paired host's. */
export function newTaskFleetMachineProjectsFrom(
  environmentId: EnvironmentId,
  projects: ReadonlyArray<Omit<EnvironmentProject, "environmentId">>,
): ReadonlyArray<EnvironmentProject> {
  return projects.map((project) => ({ ...project, environmentId }));
}

/**
 * The server config a fleet machine's new thread reads its models from: the relaying host's config with that
 * machine's providers, without the relaying host's own folders (its scratch and new-project roots are paths there).
 */
export function newTaskFleetMachineServerConfig(
  transport: ServerConfig | null,
  providers: ReadonlyArray<ServerProvider>,
): ServerConfig | null {
  if (transport === null) return null;
  const { scratchWorkspaceRoot: _scratch, newProjectsRoot: _newProjects, ...rest } = transport;
  return { ...rest, providers };
}

/** The fleet machine a New Thread environment id names, or null for a paired machine. */
export function newTaskFleetTarget(
  environmentId: EnvironmentId | null,
  machines: ReadonlyArray<NewTaskFleetMachine>,
): NewTaskFleetMachine | null {
  if (environmentId === null) return null;
  const listed = machines.find((machine) => machine.environmentId === environmentId);
  if (listed) return listed;
  const parsed = parseRemoteMachineKey(environmentId);
  if (parsed === null) return null;
  // The machine left the fleet list: keep naming it (never another machine), as unreachable.
  return {
    environmentId,
    transportEnvironmentId: parsed.environmentId as EnvironmentId,
    machine: { nodeId: parsed.nodeId, name: parsed.nodeId },
    label: parsed.nodeId,
    status: "offline",
  };
}
