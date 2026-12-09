import type { FleetMachine } from "@goat2/contracts-rs";

/**
 * The state the web shows for a machine. A machine switched Off here (`enabled === false`) still arrives as `online`
 * when Pen sees it (the host's state is presence, pen_links/fleet_rows.rs), but this host keeps no link to it and
 * probes nothing (#4778): it reads as switched off. A host without the switch (`enabled` absent) keeps its state.
 */
export type FleetMachineState = FleetMachine["status"]["state"] | "switched_off";
export function fleetMachineState(status: FleetMachine["status"]): FleetMachineState;
export function fleetMachineState(status: FleetMachine["status"] | undefined): FleetMachineState | undefined;
export function fleetMachineState(status: FleetMachine["status"] | undefined): FleetMachineState | undefined {
  if (status === undefined) return undefined;
  return status.enabled === false ? "switched_off" : status.state;
}

/** Online and not switched off here: this host can reach it now. */
export const machineOnline = (status: FleetMachine["status"]): boolean => fleetMachineState(status) === "online";

