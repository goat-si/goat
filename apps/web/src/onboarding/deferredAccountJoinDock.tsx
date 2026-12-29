// The account dock is its own chunk, fetched when the idle preload runs or a computer, a phone, a denial that can be taken back
// or a displaced fleet first needs it. All of them come from the host after the connection, so no first frame has the dock.
import { useSyncExternalStore } from "react";
import { useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { useOptionalHostClient } from "../host/HostProvider";
import { ApprovalLoadFailed } from "./ApprovalLoadFailed.tsx";
import { approvalsStore } from "./accountJoinApprovals.ts";
import { useJoinUndos } from "./joinUndoStore.ts";
import { phoneAccountAdmitsStoreFor } from "./phoneAccountAdmitsStore.ts";
import { phoneSignKeyBindsStoreFor } from "./phoneSignKeyBindsStore.ts";

export const DeferredAccountJoinDock = deferredSurface<object>(
  () => import("./AccountJoinDock.tsx").then((m) => m.AccountJoinDock),
  { failed: ApprovalLoadFailed },
);

export function AccountJoinDock() {
  const client = useOptionalHostClient();
  const approvals = approvalsStore(client);
  const phoneAdmits = phoneAccountAdmitsStoreFor(client);
  const signKeyBinds = phoneSignKeyBindsStoreFor(client);
  const requests = useSyncExternalStore(approvals.subscribe, approvals.get, approvals.get);
  const phones = useSyncExternalStore(phoneAdmits.subscribe, phoneAdmits.getSnapshot, phoneAdmits.getSnapshot);
  const keys = useSyncExternalStore(signKeyBinds.subscribe, signKeyBinds.getSnapshot, signKeyBinds.getSnapshot);
  const undos = useJoinUndos();
  const displaced = useCloudAccountStore((s) => (s.skippedLocal === true || s.data?.authenticated === true) && (s.data?.fleetResetDisplaced ?? null) !== null, client !== null);
  // An answer the dock remembers is over once its request left the list, so an empty list has nothing to keep it mounted for.
  return requests.length > 0 || phones.length > 0 || keys.length > 0 || undos.length > 0 || displaced ? <DeferredAccountJoinDock /> : null;
}
