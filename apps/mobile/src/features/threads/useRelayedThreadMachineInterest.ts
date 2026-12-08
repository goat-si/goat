import {
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  subscribeMobileFleetSnapshots,
} from "@goat/client-runtime/goat2/fleet-interest";
import type { EnvironmentId } from "@goat/contracts";
import { useCallback, useEffect, useSyncExternalStore } from "react";

import { decodeRemoteMachineThreadId } from "../../../../../packages/v1/client-runtime/src/goat2/remoteThreadIdentity";

/**
 * Keeps the machine a relayed thread runs on linked while its route is open, as a turn's card does for its thread
 * (TurnThreadCards.tsx): the environment drops a machine's cards at summary, so a thread opened from a link on a
 * machine the phone was not watching would otherwise never arrive.
 */
export function useRelayedThreadMachineInterest(
  environmentId: EnvironmentId | null,
  threadId: string | null,
): void {
  const nodeId = threadId === null ? null : (decodeRemoteMachineThreadId(threadId)?.nodeId ?? null);
  // Only the machine's name is read, as a string: the fleet publishes new snapshots on every frame it keeps (counters,
  // busy state), and selecting the whole snapshot list re-rendered the thread route on each of them.
  const readName = useCallback((): string | null => {
    if (nodeId === null) return null;
    const known = getMobileFleetSnapshots()
      .find((snapshot) => snapshot.environmentId === String(environmentId))
      ?.machines.find((machine) => machine.status.machine.nodeId === nodeId)?.status.machine;
    return known?.name.trim() || nodeId;
  }, [environmentId, nodeId]);
  const name = useSyncExternalStore(subscribeMobileFleetSnapshots, readName, readName);
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the relaying host's link to the route thread's machine while the route is open, so the thread arrives and stays live.
  useEffect(() => {
    if (environmentId === null || nodeId === null || name === null) return;
    return holdMobileMachineInterest(String(environmentId), { nodeId, name }, "visible", { open: true });
  }, [environmentId, nodeId, name]);
}
