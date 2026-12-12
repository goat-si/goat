// The machine a join handshake named (issues 5550 and 5551): code_join_start answers with the Pen node id of the machine
// joined through, and an approved account join names its approver by Pen node id (qrApproverNodeId). The fleet lists
// machines by device id and carries the Pen node each one is bound to (FleetMachine.penNodeId), so the two meet only
// there. A display name never decides: Tailscale may know the machine by another name, and another member may share it.
import type { FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import { newThreadMachineRows } from "../newThreadMachines.ts";
import { findLocalFleetMachine } from "./localMachine.ts";

/** The online remote machine of `feed` bound to Pen node `penNodeId`, or null (not bound yet, offline, or no id).
 * The feed is an argument, never read from a module store: components ship compiled by React Compiler, which keeps a
 * value computed in render until its inputs change, so the fleet feed has to be one of them. */
export function onlineFleetMachineForPenNode(
  feed: { readonly snapshot: FleetSnapshot | null; readonly live: boolean },
  penNodeId: string | null | undefined,
): MachineRef | null {
  const id = penNodeId?.trim();
  const snapshot = feed.snapshot;
  if (!id || snapshot === null) return null;
  const deviceId = snapshot.machines.find((m) => m.penNodeId === id)?.status.machine.nodeId;
  if (deviceId === undefined) return null;
  const localNodeId = findLocalFleetMachine(snapshot)?.status.machine.nodeId ?? null;
  if (deviceId === localNodeId) return null;
  const row = newThreadMachineRows(snapshot, feed.live, localNodeId, "").find((r) => r.machine?.nodeId === deviceId);
  return row?.available === true && row.machine ? row.machine : null;
}
