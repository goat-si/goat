// The code join dock is its own chunk, fetched when the idle preload runs or a machine first waits to join. The host names it after
// the connection, so no first frame has the dock.
import { useSyncExternalStore } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { useOptionalHostClient } from "../host/HostProvider";
import { ApprovalLoadFailed } from "./ApprovalLoadFailed.tsx";
import { codeJoinRequestsStore } from "./codeJoinRequests.ts";

export const DeferredCodeJoinDock = deferredSurface<object>(
  () => import("./CodeJoinDock.tsx").then((m) => m.CodeJoinDock),
  { failed: ApprovalLoadFailed },
);

export function CodeJoinDock() {
  const store = codeJoinRequestsStore(useOptionalHostClient());
  const waiting = useSyncExternalStore(store.subscribe, store.get, store.get).length > 0;
  // An answer the dock remembers is over once its request left the list, so an empty list has nothing to keep it mounted for.
  return waiting ? <DeferredCodeJoinDock /> : null;
}
