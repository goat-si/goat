// FLEET-WIRE-3 (#4502): Home's live rows: every online peer's running and needs-you threads from the fleet feed's live
// heads, as the remote thread a loaded shell names (transport environment + encodeRemoteMachineThreadId), so a tap
// opens it the way a remote shell's row does and a loaded shell always wins over its head (one row per thread).
import {
  compareFleetLiveHeadRows,
  encodeRemoteMachineThreadId,
  fleetLiveHeadRows,
  type FleetLiveHeadRow,
} from "@goat2/client";
import type { MobileFleetSnapshot } from "@goat/client-runtime/goat2/fleet-interest";
import { ThreadId, type EnvironmentId } from "@goat/contracts";

import { remoteMachineKey } from "./threadMachine";

export interface MobileLiveHeadRow extends FleetLiveHeadRow {
  /** The paired environment that relays this machine (the thread route's environment). */
  readonly environmentId: EnvironmentId;
  /** The thread's id in that environment, as a loaded remote shell has it. */
  readonly id: ThreadId;
}

const NONE: ReadonlyArray<MobileLiveHeadRow> = [];

/**
 * The live rows of the phone's fleet snapshots, in @goat2/client's order: a thread whose shell is loaded (`threads`) is
 * left out, a machine two paired hubs relay is listed once (through the first that sees it online), a machine the phone
 * is paired with directly is never listed (its threads load as its own shells), and `selectedEnvironmentId` (Home's
 * machine filter: a hub or a remote machine's key) narrows the rows to that machine or hub.
 */
export function mobileLiveHeadRows(
  snapshots: ReadonlyArray<MobileFleetSnapshot>,
  threads: ReadonlyArray<{ readonly environmentId: EnvironmentId; readonly id: string }>,
  selectedEnvironmentId: EnvironmentId | null,
): ReadonlyArray<MobileLiveHeadRow> {
  if (snapshots.length === 0) return NONE;
  const loaded = new Set(threads.map((thread) => `${thread.environmentId}\n${thread.id}`));
  const paired = new Set(snapshots.map((snapshot) => snapshot.localNodeId));
  const listed = new Set<string>();
  const rows: MobileLiveHeadRow[] = [];
  for (const snapshot of snapshots) {
    const environmentId = snapshot.environmentId as EnvironmentId;
    const projected = fleetLiveHeadRows(snapshot.machines, {
      localNodeId: snapshot.localNodeId,
      hydrated: (nodeId, threadId) => loaded.has(`${environmentId}\n${encodeRemoteMachineThreadId(nodeId, threadId)}`),
      skipNode: (nodeId) => paired.has(nodeId) || listed.has(nodeId),
    });
    for (const row of projected) {
      if (
        selectedEnvironmentId !== null &&
        selectedEnvironmentId !== environmentId &&
        selectedEnvironmentId !== remoteMachineKey(environmentId, row.nodeId)
      ) {
        continue;
      }
      rows.push({ ...row, environmentId, id: ThreadId.make(encodeRemoteMachineThreadId(row.nodeId, row.threadId)) });
    }
    for (const machine of snapshot.machines) {
      const nodeId = machine.status.machine.nodeId;
      if (nodeId !== snapshot.localNodeId && machine.status.state === "online") listed.add(nodeId);
    }
  }
  return rows.length === 0 ? NONE : rows.sort(compareFleetLiveHeadRows);
}
