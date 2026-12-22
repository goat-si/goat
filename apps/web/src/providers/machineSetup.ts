// Whether Settings > Providers can open another machine now, for the model picker's sign-in strip. The rule is the one
// Settings applies itself (settings/settingsScope.tsx): this window's host must forward settings, and the machine must be
// online. A state not known yet counts as ready, because Settings shows that wait on its own page.
import { useSyncExternalStore } from "react";
import { createClientWatch } from "@goat2/client";
import type { FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import { readFleetSnapshot, watchFleetSnapshot } from "../fleet/fleetSnapshot.ts";
import { findLocalFleetMachine } from "../fleet/localMachine.ts";
import { fleetMachineState } from "../fleet/machineState.ts";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useHostCapability } from "../host/hostCapabilityHook.ts";

export type MachineSetupState =
  | "ready"
  | "offline"
  /** Switched off here, GOAT not running there, blocked: Settings asks to reconnect it. */
  | "unreachable"
  | "update_needed"
  | "removed"
  /** This window's own host is too old to run the step on another machine. */
  | "host_outdated";

export interface MachineSetup {
  readonly state: MachineSetupState;
  /** The machine's name, from the reference or the fleet; null when neither has one. */
  readonly name: string | null;
}

/** What the button would do there: open the page, or let the person sign in or install from it. */
export type MachineSetupStep = "open" | "sign-in" | "install";

export function resolveMachineSetup(
  machine: MachineRef,
  snapshot: FleetSnapshot | null,
  host: { readonly remoteSettings: boolean | null; readonly remoteStep: boolean | null },
): MachineSetup {
  const row = snapshot?.machines.find((m) => m.status.machine.nodeId === machine.nodeId) ?? null;
  const name = machine.name.trim() || row?.status.machine.name.trim() || null;
  if (row !== null && row === findLocalFleetMachine(snapshot)) return { state: "ready", name };
  if (host.remoteSettings === false || host.remoteStep === false) return { state: "host_outdated", name };
  if (snapshot === null) return { state: "ready", name };
  if (row === null) return { state: "removed", name };
  const state = fleetMachineState(row.status);
  if (state === "online") return { state: "ready", name };
  if (state === "offline") return { state: "offline", name };
  if (state === "update_needed") return { state: "update_needed", name };
  return { state: "unreachable", name };
}

const flags = createClientWatch<"remoteProviderFlows" | "remoteProviderSetup", boolean | null>();
const NO_SUBSCRIBE = () => () => {};

/** null without a machine: the picker belongs to this machine. */
export function useMachineSetup(machine: MachineRef | null, step: MachineSetupStep): MachineSetup | null {
  const client = useOptionalHostClient();
  const remote = machine !== null && client !== null;
  const remoteSettings = useHostCapability(remote ? client : null, "remoteSettings");
  const watchesFleet = remote && typeof client.watchFleet === "function";
  const snapshot = useSyncExternalStore(watchesFleet ? watchFleetSnapshot(client) : NO_SUBSCRIBE, () => (watchesFleet ? readFleetSnapshot(client) : null), () => null);
  // Sign-in and install on another machine each have their own host_status flag (@goat2/client remoteCommandGates.ts).
  const flag = step === "sign-in" ? "remoteProviderFlows" : step === "install" ? "remoteProviderSetup" : null;
  const watchesFlag = remote && flag !== null && typeof client.watchHostStatus === "function";
  const remoteStep = useSyncExternalStore(
    (onChange) => (watchesFlag ? flags.subscribe(client, flag, (emit) => client.watchHostStatus((status) => emit(status === null ? null : status[flag] === true)), onChange) : () => {}),
    () => (watchesFlag ? flags.read(client, flag) : null),
    () => null,
  );
  return machine === null ? null : resolveMachineSetup(machine, snapshot, { remoteSettings, remoteStep });
}
