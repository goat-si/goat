import { useEffect, useState } from "react";
import type { HostAdmission, HostPressure, MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import { useWebT } from "../i18n/index.ts";
import { machineSample, useFleetLoad } from "../v1/seam/goat2/hostLoad.ts";
import { StatusBanners } from "./StatusBanners.tsx";

type Reading = { pressure: HostPressure; admission: HostAdmission };

export function PressureHoldBanner({ threadId, machine }: { threadId: string; machine?: MachineRef | undefined }) {
  const client = useOptionalHostClient();
  const [local, setLocal] = useState<Reading | null>(null);
  const { snapshot, connected } = useFleetLoad(machine !== undefined);
  const tr = useWebT();
  useEffect(() => {
    setLocal(null);
    if (machine || !client || typeof client.watchHostStatus !== "function") return;
    return client.watchHostStatus(setLocal);
  }, [client, machine?.nodeId]);
  const reading = machine ? machineSample(snapshot, connected, machine.nodeId) : local;
  if (!reading?.admission?.waitingThreadIds?.includes(threadId)) return null;
  // This suffix is emitted only for an active hard-resource hold, including during recovery.
  // A critical load or a legacy host must not acquire a fabricated recovery condition.
  const reasons = reading.pressure?.reasons?.filter((r) =>
    r.level === "critical" && ["memory", "disk", "thermal"].includes(r.signal) &&
    /; runs resume after triggering resources are observed healthy for \d+(?:\.\d+)? seconds$/.test(r.message),
  ) ?? [];
  if (reasons.length === 0) return null;
  return <StatusBanners items={[{ id: "pressure-hold", kind: "pressure-hold", label: tr("status.pressureHold.label", { machine: machine?.name || machine?.nodeId || tr("status.pressureHold.thisMachine") }), detail: reasons.map((r) => r.message).join(" · ") }]} />;
}
