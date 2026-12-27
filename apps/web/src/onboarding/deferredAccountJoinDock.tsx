// The account dock is its own chunk, fetched when the idle preload runs or a computer, a phone, a denial that can be taken back
// or a displaced fleet first needs it. All of them come from the host after the connection, so no first frame has the dock.
import { useState, useSyncExternalStore } from "react";
import { useCloudAccountStore } from "../auth/cloudAccountClient.ts";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { useOptionalHostClient } from "../host/HostProvider";
import { approvalsStore } from "./accountJoinApprovals.ts";
import { useJoinUndos } from "./joinUndoStore.ts";
import { phoneAccountAdmitsStore } from "./phoneAccountAdmitsStore.ts";
import { phoneSignKeyBindsStore } from "./phoneSignKeyBindsStore.ts";

export const DeferredAccountJoinDock = deferredSurface<object>(
  () => import("./AccountJoinDock.tsx").then((m) => m.AccountJoinDock),
  { failed: DeferredLoadFailedToast },
);

export function AccountJoinDock() {
  const client = useOptionalHostClient();
  const approvals = approvalsStore(client);
  const requests = useSyncExternalStore(approvals.subscribe, approvals.get, approvals.get);
  const phones = useSyncExternalStore(phoneAccountAdmitsStore.subscribe, phoneAccountAdmitsStore.getSnapshot, phoneAccountAdmitsStore.getSnapshot);
  const keys = useSyncExternalStore(phoneSignKeyBindsStore.subscribe, phoneSignKeyBindsStore.getSnapshot, phoneSignKeyBindsStore.getSnapshot);
  const undos = useJoinUndos();
  const displaced = useCloudAccountStore((s) => (s.data?.fleetResetDisplaced ?? null) !== null, client !== null);
  const needed = requests.length > 0 || phones.length > 0 || keys.length > 0 || undos.length > 0 || displaced;
  // Kept from then on: the dock remembers which requests were answered.
  const [mounted, setMounted] = useState(needed);
  if (needed && !mounted) setMounted(true);
  return mounted ? <DeferredAccountJoinDock /> : null;
}
