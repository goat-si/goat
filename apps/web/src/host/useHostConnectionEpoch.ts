// Synchronous host connection epoch for reconnect recovery: returns -1 while offline/connecting and the current
// disconnectCount (0, 1, 2, ...) while open, using HostClient.subscribeConnection so even same-frame or background-tab
// drop/reconnect transitions wake consumers without waiting for requestAnimationFrame.
//
// A host-client double without getSnapshot (tests that mock useClient with only the commands they need) reads as
// connected with no reconnects, as these callers behaved before the epoch existed; one without subscribe never updates.
// HostClient's getSnapshot, subscribe and subscribeConnection are arrow properties, so passing them unbound is safe.
import { useSyncExternalStore } from "react";
import type { HostClient } from "./client.ts";

const NOOP_SUBSCRIBE = () => () => {};

export function useHostConnectionEpoch(client: HostClient | null): number {
  const subscribe =
    typeof client?.subscribeConnection === "function"
      ? client.subscribeConnection
      : typeof client?.subscribe === "function"
        ? client.subscribe
        : NOOP_SUBSCRIBE;
  const read = () => {
    if (client === null) return -1;
    if (typeof client.getSnapshot !== "function") return 0;
    const snap = client.getSnapshot();
    if (snap.accessRefused || snap.intentionallyClosed) return -1;
    if (snap.connection !== undefined && snap.connection !== "open") return -1;
    return snap.disconnectCount ?? 0;
  };
  return useSyncExternalStore(subscribe, read, () => -1);
}
