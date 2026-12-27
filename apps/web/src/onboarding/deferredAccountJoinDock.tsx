// The account dock is its own chunk, fetched when the idle preload runs or a computer, a phone, a denial that can be taken back
// or a displaced fleet first needs it. All of them come from the host after the connection, so no first frame has the dock.
import { useSyncExternalStore } from "react";
import { useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { useOptionalHostClient } from "../host/HostProvider";
import { ApprovalLoadFailed } from "./ApprovalLoadFailed.tsx";
import { approvalsStore } from "./accountJoinApprovals.ts";
import { useJoinUndos } from "./joinUndoStore.ts";
import { phoneAccountAdmitsStore } from "./phoneAccountAdmitsStore.ts";
import { phoneSignKeyBindsStore } from "./phoneSignKeyBindsStore.ts";

export const DeferredAccountJoinDock = deferredSurface<object>(
  () => import("./AccountJoinDock.tsx").then((m) => m.AccountJoinDock),
  { failed: ApprovalLoadFailed },
);

export function AccountJoinDock() {
  const client = useOptionalHostClient();
  const approvals = approvalsStore(client);
  const requests = useSyncExternalStore(approvals.subscribe, approvals.get, approvals.get);
  const phones = useSyncExternalStore(phoneAccountAdmitsStore.subscribe, phoneAccountAdmitsStore.getSnapshot, phoneAccountAdmitsStore.getSnapshot);
  const keys = useSyncExternalStore(phoneSignKeyBindsStore.subscribe, phoneSignKeyBindsStore.getSnapshot, phoneSignKeyBindsStore.getSnapshot);
  const undos = useJoinUndos();
  const displaced = useCloudAccountStore((s) => (s.skippedLocal === true || s.data?.authenticated === true) && (s.data?.fleetResetDisplaced ?? null) !== null, client !== null);
  // An answer the dock remembers is over once its request left the list, so an empty list has nothing to keep it mounted for.
  return requests.length > 0 || phones.length > 0 || keys.length > 0 || undos.length > 0 || displaced ? <DeferredAccountJoinDock /> : null;
}
