// Whether this host forwards the thread commands of REMOTE_THREAD_OPS that need host status remoteThreadCommands
// (model/mode changes, queue edits, rename, settle/snooze/pin, ...) to a remote thread's machine. Controls of a thread
// on another machine work when this is true and say why when it is false (an older host).
import { useSyncExternalStore } from "react";
import { useClient } from "./HostProvider.tsx";
import { useEffect, useState } from "react";
import type { FleetSnapshot, MachineRef } from "@goat2/contracts-rs";
import type { HostStatus } from "./hostStatus.ts";

export function limitRecoverySupported(status: HostStatus | null, fleet: FleetSnapshot | null, machine?: MachineRef | null): boolean {
  if (status?.limitRecoveryCommands !== true) return false;
  if (!machine) return true;
  const owner = fleet?.machines.find((entry) => entry.status.machine.nodeId === machine.nodeId);
  return owner?.status.state === "online" && owner.status.limitRecoveryCommands === true;
}

export function useLimitRecoverySupported(machine?: MachineRef | null): boolean {
  const client = useClient();
  const [status, setStatus] = useState<HostStatus | null>(null);
  const [fleet, setFleet] = useState<FleetSnapshot | null>(null);
  // ratchet-allow react-effect-hooks -- Subscribe to live host capabilities and release the feed on unmount.
  useEffect(() => client.watchHostStatus(setStatus), [client]);
  // ratchet-allow react-effect-hooks -- Subscribe to the remote owner's live capability only while a remote card is open.
  useEffect(() => {
    if (!machine) { setFleet(null); return; }
    return client.watchFleet((feed) => setFleet(feed.unavailable ? null : feed.snapshot));
  }, [client, machine?.nodeId]);
  return limitRecoverySupported(status, fleet, machine);
}

/** Whether this host reads a remote thread's skills from its machine (host status remoteSkills). */
export function useRemoteSkills(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteSkills() === true,
    () => false,
  );
}

/** Whether this host forwards a remote thread's pinned reorder and held-turn stop (host status remoteMoreThreadCommands). */
export function useRemoteMoreThreadCommands(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteMoreThreadCommands() === true,
    () => false,
  );
}

export function useRemoteThreadCommands(): boolean {
  const client = useClient();
  return useSyncExternalStore(
    (onChange) => client.watchHostStatus(() => onChange()),
    () => client.remoteThreadCommands() === true,
    () => false,
  );
}

