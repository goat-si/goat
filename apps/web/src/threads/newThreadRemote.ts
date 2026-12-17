import { withoutPersistence } from "@goat2/client/persistence";
import type { MachineRef, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { defaultSelection, startableSelection, type Selection } from "../providers/ModelChip.tsx";
import { readNewThreadDraft } from "../newThreadDraft.ts";
import { threadKey } from "../host/threadIdentity.ts";

export function selectionForMachine(
  picked: { machine: string; selection: Selection } | null,
  machine: string,
  providers: ServerProviderEntry[] | null,
  remote: boolean,
  fallback?: Selection | null,
): Selection | null {
  if (remote && providers === null) return null;
  if (picked?.machine === machine) return picked.selection;
  if (providers !== null) {
    for (const candidate of [picked?.selection, fallback]) {
      if (candidate && startableSelection(candidate, providers, null).ok) return withoutPersistence(candidate);
    }
  }
  return defaultSelection(providers);
}

/** A remote thread's card key in the client store (machine-scoped since L1 S2). */
export function remoteThreadKey(threadId: string, machine: MachineRef): string {
  return threadKey(threadId, machine);
}

export function knownRemoteThread(cards: Readonly<Record<string, ThreadCard>>, threadId: string, machine: MachineRef): boolean {
  return cards[remoteThreadKey(threadId, machine)]?.machine?.nodeId === machine.nodeId;
}

export async function waitForRemoteThread(
  cards: () => Readonly<Record<string, ThreadCard>>,
  threadId: string,
  machine: MachineRef,
  isMounted: () => boolean,
  onReady?: (key: string) => void,
): Promise<string | null> {
  // Both Send and Cmd+J reset the accepted draft before waiting for its remote card.
  const generation = readNewThreadDraft().generation;
  for (let attempt = 0; attempt <= 32 && isMounted() && readNewThreadDraft().generation === generation; attempt++) {
    if (knownRemoteThread(cards(), threadId, machine)) {
      const key = remoteThreadKey(threadId, machine);
      onReady?.(key);
      return key;
    }
    if (attempt < 32) await new Promise<void>((resolve) => setTimeout(resolve, 250));
  }
  return null;
}
