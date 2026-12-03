import type { MachineRef } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { findThreadCard } from "../../../../host/threadIdentity";

const noSubscribe = () => () => {};

export function useRemoteThreadMachine(threadId: string | null): MachineRef | null {
  const client = useOptionalHostClient();
  const readable = client && typeof client.subscribe === "function" && typeof client.getSnapshot === "function";
  return useSyncExternalStore(readable ? client.subscribe : noSubscribe, () => {
    if (!readable || !threadId) return null;
    return findThreadCard(client.getSnapshot().state.cards, threadId)?.machine ?? null;
  }, () => null);
}

export function remoteSurfaceMessage(surface: string, machine: MachineRef): string {
  return `${surface} on ${machine.name.trim() || machine.nodeId} isn't available yet · Local threads only for now`;
}

export function RemoteSurfaceNotice({ surface, machine }: { readonly surface: string; readonly machine: MachineRef }) {
  return <div role="status" className="p-3 text-xs text-muted-foreground">{remoteSurfaceMessage(surface, machine)}</div>;
}
