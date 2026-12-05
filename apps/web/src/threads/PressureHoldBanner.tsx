import { useMemo, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostStatus } from "../host/hostStatus.ts";
import { useWebT } from "../i18n/index.ts";
import { machineSample, useFleetLoad } from "../v1/seam/goat2/hostLoad.ts";
import { StatusBanners } from "./StatusBanners.tsx";

type StatusClient = { watchHostStatus: (cb: (status: HostStatus | null) => void) => () => void };

function statusStore(client: StatusClient | null) {
  let snapshot: HostStatus | null = null;
  return {
    getSnapshot: () => snapshot,
    subscribe: (notify: () => void) => {
      if (!client) return () => {};
      let active = true;
      const stop = client.watchHostStatus((status) => {
        if (!active) return;
        snapshot = status;
        notify();
      });
      return () => { active = false; stop(); snapshot = null; };
    },
  };
}

function useLocalStatus(client: StatusClient | null, enabled: boolean) {
  const store = useMemo(() => statusStore(enabled ? client : null), [client, enabled]);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, () => null);
}

export function PressureHoldBanner({ threadId, machine }: { threadId: string; machine?: MachineRef | undefined }) {
  const client = useOptionalHostClient();
  const local = useLocalStatus(client && typeof client.watchHostStatus === "function" ? client : null, !machine);
  const { snapshot, connected } = useFleetLoad(machine !== undefined);
  const tr = useWebT();
  const reading = machine ? machineSample(snapshot, connected, machine.nodeId) : local;
  if (reading?.pressure?.hardHold !== true || !reading.admission?.waitingThreadIds?.includes(threadId)) return null;
  // Only the host can identify a measured hard hold; legacy and soft-pressure hosts omit it.
  const reasons = reading.pressure?.reasons?.filter((r) =>
    r.level === "critical" && ["memory", "disk", "thermal"].includes(r.signal),
  ) ?? [];
  if (reasons.length === 0) return null;
  return <StatusBanners items={[{ id: "pressure-hold", kind: "pressure-hold", label: tr("status.pressureHold.label", { machine: machine?.name || machine?.nodeId || tr("status.pressureHold.thisMachine") }), detail: reasons.map((r) => r.message).join(" · ") }]} />;
}
