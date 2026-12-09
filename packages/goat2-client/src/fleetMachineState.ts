import type { FleetMachine } from "@goat2/contracts-rs";

/**
 * The state a client shows for a fleet machine. A machine switched Off here (`enabled === false`) still arrives as
 * `online` while Pen sees it (the host's state is presence, pen_links/fleet_rows.rs), but this host keeps no link to it
 * and probes nothing (#4778): it reads as switched off, and its work and live heads are from before the switch. A host
 * without the switch (`enabled` absent) keeps its state. The web's apps/web/src/fleet/machineState.ts reads the same way.
 */
export type FleetMachineState = FleetMachine["status"]["state"] | "switched_off";
export function fleetMachineState(status: FleetMachine["status"]): FleetMachineState;
export function fleetMachineState(status: FleetMachine["status"] | undefined): FleetMachineState | undefined;
export function fleetMachineState(status: FleetMachine["status"] | undefined): FleetMachineState | undefined {
  if (status === undefined) return undefined;
  return status.enabled === false ? "switched_off" : status.state;
}

/** Online and not switched off here: this host reaches it now, so its counts and live heads are current. */
export const fleetMachineOnline = (status: FleetMachine["status"]): boolean => fleetMachineState(status) === "online";
