import type { MachineRef } from "@goat2/contracts-rs";
import { useSyncExternalStore } from "react";
import { useOptionalHostClient } from "../../../../host/HostProvider";
import { findThreadCard } from "../../../../host/threadIdentity";
import { t, useWebLocale, type WebTranslationKey } from "../../../../i18n";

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
  const keys: Readonly<Record<string, WebTranslationKey>> = {
    Files: "remote.surface.files",
    "File search": "remote.surface.fileSearch",
    "Content search": "remote.surface.contentSearch",
    Terminal: "remote.surface.terminal",
    "Version control": "remote.surface.versionControl",
  };
  const key = keys[surface];
  return t(key ?? "remote.surface.unavailable", { machine: machine.name.trim() || machine.nodeId });
}

export function RemoteSurfaceNotice({ surface, machine }: { readonly surface: string; readonly machine: MachineRef }) {
  useWebLocale();
  return <div role="status" className="p-3 text-xs text-muted-foreground">{remoteSurfaceMessage(surface, machine)}</div>;
}
