import type { MachineRef } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../host/HostProvider";
import { findThreadCard } from "../host/threadIdentity";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { useWebT, webT } from "../i18n/index.ts";

const noSubscribe = () => () => {};

export function useRemoteThreadMachine(threadId: string | null): MachineRef | null {
  const client = useOptionalHostClient();
  const readable = client && typeof client.subscribe === "function" && typeof client.getSnapshot === "function";
  return useSyncExternalStore(readable ? cardsSubscribeOf(client) : noSubscribe, () => {
    if (!readable || !threadId) return null;
    return findThreadCard(client.getSnapshot().state.cards, threadId)?.machine ?? null;
  }, () => null);
}

export function remoteSurfaceMessage(surface: string, machine: MachineRef): string {
  return webT("remote.surfaceUnavailable", { surface, machine: machine.name.trim() || machine.nodeId });
}

export function RemoteSurfaceNotice({ surface, machine }: { readonly surface: string; readonly machine: MachineRef }) {
  const t = useWebT();
  return <div role="status" className="p-3 text-xs text-muted-foreground">{t("remote.surfaceUnavailable", { surface, machine: machine.name.trim() || machine.nodeId })}</div>;
}
