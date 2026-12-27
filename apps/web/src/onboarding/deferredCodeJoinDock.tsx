// The code join dock is its own chunk, fetched when the idle preload runs or a machine first waits to join. The host names it after
// the connection, so no first frame has the dock.
import { useState, useSyncExternalStore } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { useOptionalHostClient } from "../host/HostProvider";
import { codeJoinRequestsStore } from "./codeJoinRequests.ts";

export const DeferredCodeJoinDock = deferredSurface<object>(
  () => import("./CodeJoinDock.tsx").then((m) => m.CodeJoinDock),
  { failed: DeferredLoadFailedToast },
);

export function CodeJoinDock() {
  const store = codeJoinRequestsStore(useOptionalHostClient());
  const waiting = useSyncExternalStore(store.subscribe, store.get, store.get).length > 0;
  // Kept from then on: the dock remembers which requests were answered.
  const [mounted, setMounted] = useState(waiting);
  if (waiting && !mounted) setMounted(true);
  return mounted ? <DeferredCodeJoinDock /> : null;
}
