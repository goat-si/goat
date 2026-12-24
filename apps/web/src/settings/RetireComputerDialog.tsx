// Removing the replaced computer: the fleet's own decommission dialog, for exactly that computer. The host asks for the
// typed device id there, so one click never removes a computer by itself.
import type { FleetSnapshot } from "@goat2/contracts-rs";
import { FleetDecommissionDialog } from "../fleet/FleetDecommissionDialog.tsx";
import { useFleetControlSync } from "../fleet/fleetControlClient.ts";

export interface RetireComputerDialogProps {
  readonly nodeId: string;
  readonly fleet: FleetSnapshot | null;
  readonly live: boolean;
  readonly onClose: () => void;
}

export function RetireComputerDialog({ nodeId, fleet, live, onClose }: RetireComputerDialogProps) {
  const control = useFleetControlSync(fleet, live);
  const decommission = control.onDecommission;
  const name = fleet?.machines.find((m) => m.status.machine.nodeId === nodeId)?.status.machine.name;
  if (decommission === undefined) return null;
  return (
    <FleetDecommissionDialog
      machineId={nodeId}
      machineLabel={name || nodeId}
      record={control.decommissions[nodeId]}
      onRequest={(options, action) => decommission(nodeId, options, action)}
      onClose={onClose}
    />
  );
}
