import type { MachineRef, ServerProviderEntry, ThreadCard } from "@goat2/contracts-rs";
import { defaultSelection, type Selection } from "../providers/ModelChip.tsx";

export function selectionForMachine(picked: { machine: string; selection: Selection } | null, machine: string, providers: ServerProviderEntry[] | null, remote: boolean): Selection | null {
  if (remote && providers === null) return null;
  return (picked?.machine === machine ? picked.selection : null) ?? defaultSelection(providers);
}

export function knownRemoteThread(cards: Readonly<Record<string, ThreadCard>>, threadId: string, machine: MachineRef): boolean {
  return cards[threadId]?.machine?.nodeId === machine.nodeId;
}
