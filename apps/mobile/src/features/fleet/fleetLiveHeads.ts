// FLEET-WIRE-3 (#4502): Home's live rows: every online peer's running and needs-you threads from the fleet feed's live
// heads, as the remote thread a loaded shell names (transport environment + encodeRemoteMachineThreadId), so a tap
// opens it the way a remote shell's row does and a loaded shell always wins over its head (one row per thread).
import {
  compareFleetLiveHeadRows,
  decodeRemoteMachineThreadId,
  encodeRemoteMachineThreadId,
  fleetLiveHeadRows,
  fleetLiveHeadsOf,
  fleetMachineOnline,
  type FleetLiveHeadRow,
} from "@goat2/client";
import type { MobileFleetSnapshot } from "@goat2/client/fleet-interest";
import { ThreadId, type EnvironmentId } from "@goat2/contracts";

import { remoteMachineKey, threadMachineKey } from "./threadMachine";

export interface MobileLiveHeadRow extends FleetLiveHeadRow {
  /** The paired environment that relays this machine (the thread route's environment). */
  readonly environmentId: EnvironmentId;
  /** The thread's id in that environment, as a loaded remote shell has it. */
  readonly id: ThreadId;
}

const NONE: ReadonlyArray<MobileLiveHeadRow> = [];

/** What of a thread shell decides whether Home's list shows it (threadListV2's archive and machine filters). */
export interface ListedThread {
  readonly environmentId: EnvironmentId;
  readonly id: string;
  readonly archivedAt?: string | null | undefined;
  readonly source?: { readonly remoteMachine?: { readonly nodeId: string } | undefined } | undefined;
}

/** A machine a hub can list from: online and not switched off on that hub, uncached, with a well-formed live heads digest. */
function hasUsableHeads(machine: MobileFleetSnapshot["machines"][number]): boolean {
  return fleetMachineOnline(machine.status) && machine.cached !== true && fleetLiveHeadsOf(machine) !== undefined;
}

/**
 * The live rows of the phone's fleet snapshots, in @goat2/client's order. A thread whose shell the list shows is left out,
 * through whichever hub it loaded; a shell the list hides (archived, or outside the machine filter) does not count, so its
 * head lists. `selectedEnvironmentId` is Home's machine filter as threadListV2 applies it (`threadMachineKey`): a peer's
 * key lists that peer through that hub, a hub's own key lists only that hub's own threads (no peer rows). Each peer is
 * listed through one hub, the first the filter keeps that holds usable heads for it; a machine the phone is paired with
 * directly is never listed (its threads load as its own shells).
 * A subagent (a head with a parent thread) never gets a row of its own: it folds under its live parent's row, and when
 * that parent is loaded here (listed by its own row) or idle, the subagent is part of that thread, not top-level work.
 */
export function mobileLiveHeadRows(
  snapshots: ReadonlyArray<MobileFleetSnapshot>,
  threads: ReadonlyArray<ListedThread>,
  selectedEnvironmentId: EnvironmentId | null,
): ReadonlyArray<MobileLiveHeadRow> {
  if (snapshots.length === 0) return NONE;
  const paired = new Map(snapshots.map((snapshot) => [snapshot.environmentId, snapshot.localNodeId]));
  const pairedNodes = new Set(paired.values());
  // Loaded threads by machine and raw id, whichever hub relays them: a remote shell names its machine in its id, a
  // directly paired machine's own shells are that machine's threads.
  const loaded = new Set<string>();
  for (const thread of threads) {
    if (thread.archivedAt != null) continue;
    if (selectedEnvironmentId !== null && threadMachineKey(thread) !== selectedEnvironmentId) continue;
    const remote = decodeRemoteMachineThreadId(thread.id);
    const nodeId = remote?.nodeId ?? paired.get(thread.environmentId);
    if (nodeId !== undefined) loaded.add(`${nodeId}\n${remote?.threadId ?? thread.id}`);
  }
  const keeps = (environmentId: EnvironmentId, nodeId: string) =>
    selectedEnvironmentId === null || selectedEnvironmentId === remoteMachineKey(environmentId, nodeId);
  const hubOf = new Map<string, EnvironmentId>();
  for (const snapshot of snapshots) {
    const environmentId = snapshot.environmentId as EnvironmentId;
    for (const machine of snapshot.machines) {
      const nodeId = machine.status.machine.nodeId;
      if (pairedNodes.has(nodeId) || hubOf.has(nodeId) || !hasUsableHeads(machine) || !keeps(environmentId, nodeId)) continue;
      hubOf.set(nodeId, environmentId);
    }
  }
  const rows: MobileLiveHeadRow[] = [];
  // Subagent heads by machine and thread: a folded row's root that has a parent is a child whose parent is not live here.
  const children = new Set<string>();
  for (const snapshot of snapshots) {
    for (const machine of snapshot.machines) {
      for (const head of fleetLiveHeadsOf(machine)?.heads ?? []) {
        if (head.parentThreadId) children.add(`${machine.status.machine.nodeId}\n${head.threadId}`);
      }
    }
  }
  for (const snapshot of snapshots) {
    const environmentId = snapshot.environmentId as EnvironmentId;
    const projected = fleetLiveHeadRows(snapshot.machines, {
      localNodeId: snapshot.localNodeId,
      hydrated: (nodeId, threadId) => loaded.has(`${nodeId}\n${threadId}`),
      skipNode: (nodeId) => hubOf.get(nodeId) !== environmentId,
    });
    for (const row of projected) {
      if (children.has(`${row.nodeId}\n${row.threadId}`)) continue;
      rows.push({ ...row, environmentId, id: ThreadId.make(encodeRemoteMachineThreadId(row.nodeId, row.threadId)) });
    }
  }
  return rows.length === 0 ? NONE : rows.sort(compareFleetLiveHeadRows);
}
