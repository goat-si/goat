import { useMemo, useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useOptionalHostClient } from "../host/HostProvider.tsx";
import type { HostStatus } from "../host/hostStatus.ts";
import { useWebT } from "../i18n/index.ts";
import { machineSample, useFleetLoad } from "@v1/surfaces";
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
  const position = reading?.admission?.waitingThreadIds?.indexOf(threadId) ?? -1;
  if (!reading || position < 0) return null;
  const machineName = machine?.name || machine?.nodeId || tr("status.pressureHold.thisMachine");
  // Only the host can identify a measured hard hold; legacy and soft-pressure hosts omit it.
  const hardHold = reading.pressure?.hardHold === true;
  const reasons = !hardHold ? [] : reading.pressure?.reasons?.filter((r) =>
    r.level === "critical" && ["memory", "disk", "thermal"].includes(r.signal),
  ) ?? [];
  if (reasons.length > 0) {
    return <StatusBanners items={[{ id: "pressure-hold", kind: "pressure-hold", label: tr("status.pressureHold.label", { machine: machineName }), detail: reasons.map((r) => r.message).join(" · ") }]} />;
  }
  // A hard hold starts no run at all, so "one at a time" would be wrong; without a reason to show it stays quiet.
  if (hardHold) return null;
  // Listed without a measured hard hold: the host gives out one run slot at a time while it is busy
  // (sched.rs admission), so this run waits its turn in the order waitingThreadIds gives.
  const ahead = position === 0 ? tr("status.slotWait.next") : tr("status.slotWait.ahead", { count: position });
  return <StatusBanners items={[{ id: "slot-wait", kind: "pressure-hold", label: tr("status.slotWait.label", { machine: machineName }), detail: `${ahead} · ${tr("status.slotWait.detail")}` }]} />;
}
