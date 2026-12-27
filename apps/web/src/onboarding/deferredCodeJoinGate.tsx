// The code join gate is its own chunk. Only a computer alone in its fleet, on a host that can look on the tailnet, is ever offered
// another one, and only after the tailnet answered, so no first frame has the gate.
import { useState } from "react";
import { deferredSurface } from "../deferredSurface.ts";
import { DeferredLoadFailedToast } from "../DeferredLoadFailed.tsx";
import { useOptionalHostClient } from "../host/HostProvider";
import { useMachineIdentity } from "../identity/machineIdentity.ts";
import { identityIsAlone, readCodeJoinDismissed, useCodeJoinCapability } from "./codeJoinEligibility.ts";

const DeferredCodeJoinGate = deferredSurface<object>(
  () => import("./CodeJoinGate.tsx").then((m) => m.CodeJoinGate),
  { failed: DeferredLoadFailedToast },
);

export function CodeJoinGate() {
  const client = useOptionalHostClient();
  const { state } = useMachineIdentity();
  const codeJoin = useCodeJoinCapability(client, "codeJoin");
  const tailnet = useCodeJoinCapability(client, "tailnetPeers");
  const [dismissed] = useState(readCodeJoinDismissed);
  const offered = codeJoin && tailnet && !dismissed && identityIsAlone(state);
  // Kept from then on: a machine that joined is no longer alone, and the gate still says so.
  const [mounted, setMounted] = useState(offered);
  if (offered && !mounted) setMounted(true);
  return mounted ? <DeferredCodeJoinGate /> : null;
}
