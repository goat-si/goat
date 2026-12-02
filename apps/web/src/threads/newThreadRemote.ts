import type { MachineRef, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { defaultSelection, type Selection } from "../providers/ModelChip.tsx";

export function selectionForMachine(picked: { machine: string; selection: Selection } | null, machine: string, providers: ServerProviderEntry[] | null, remote: boolean): Selection | null {
  if (remote && providers === null) return null;
  return (picked?.machine === machine ? picked.selection : null) ?? defaultSelection(providers);
}

// Switch this to threadKey(threadId, machine) when machine-scoped cards land.
export function remoteThreadKey(threadId: string, _machine: MachineRef): string {
  return threadId;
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
