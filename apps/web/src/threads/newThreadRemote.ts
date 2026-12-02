import type { MachineRef, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { defaultSelection, type Selection } from "../providers/ModelChip.tsx";
import { threadKey } from "../host/threadIdentity.ts";

export function selectionForMachine(picked: { machine: string; selection: Selection } | null, machine: string, providers: ServerProviderEntry[] | null, remote: boolean): Selection | null {
  if (remote && providers === null) return null;
  return (picked?.machine === machine ? picked.selection : null) ?? defaultSelection(providers);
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
): Promise<string | null> {
  for (let attempt = 0; attempt <= 32 && isMounted(); attempt++) {
    if (knownRemoteThread(cards(), threadId, machine)) return remoteThreadKey(threadId, machine);
    if (attempt < 32) await new Promise<void>((resolve) => setTimeout(resolve, 250));
  }
  return null;
}
