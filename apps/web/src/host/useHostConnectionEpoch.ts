// Synchronous host connection epoch for reconnect recovery: returns -1 while offline/connecting and the current
// disconnectCount (0, 1, 2, ...) while open, using HostClient.subscribeConnection so even same-frame or background-tab
// drop/reconnect transitions wake consumers without waiting for requestAnimationFrame.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";

const NOOP_SUBSCRIBE = () => () => {};

export function useHostConnectionEpoch(client: HostClient | null): number {
  const subscribe =
    client === null
      ? NOOP_SUBSCRIBE
      : typeof client.subscribeConnection === "function"
        ? client.subscribeConnection
        : client.subscribe;
  const read = () => {
    if (client === null) return -1;
    const snap = client.getSnapshot();
    if (snap.connection !== undefined && snap.connection !== "open") return -1;
    return snap.disconnectCount ?? 0;
  };
  return useSyncExternalStore(subscribe, read, () => -1);
}
