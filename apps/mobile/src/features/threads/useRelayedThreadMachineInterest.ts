import {
  getMobileFleetSnapshots,
  holdMobileMachineInterest,
  subscribeMobileFleetSnapshots,
} from "@goat/client-runtime/goat2/fleet-interest";
import type { EnvironmentId } from "@goat/contracts";
import { useEffect, useSyncExternalStore } from "react";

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
  const snapshots = useSyncExternalStore(
    subscribeMobileFleetSnapshots,
    getMobileFleetSnapshots,
    getMobileFleetSnapshots,
  );
  const known =
    nodeId === null
      ? undefined
      : snapshots
          .find((snapshot) => snapshot.environmentId === String(environmentId))
          ?.machines.find((machine) => machine.status.machine.nodeId === nodeId)?.status.machine;
  const name = known?.name.trim() || nodeId;
  // oxlint-disable-next-line goat/react-effect-budget -- Holds the relaying host's link to the route thread's machine while the route is open, so the thread arrives and stays live.
  useEffect(() => {
    if (environmentId === null || nodeId === null || name === null) return;
    return holdMobileMachineInterest(String(environmentId), { nodeId, name }, "visible", { open: true });
  }, [environmentId, nodeId, name]);
}
