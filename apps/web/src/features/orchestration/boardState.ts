// Which thread group the Live Orchestration Board shows (one board at a time), outside React so a section header or a
// palette entry can open it.
import { useSyncExternalStore } from "react";

let openGroupId: string | null = null;
const listeners = new Set<() => void>();

export function openOrchestrationBoard(groupId: string): void {
  openGroupId = groupId;
  for (const listener of [...listeners]) listener();
}

export function closeOrchestrationBoard(): void {
  if (openGroupId === null) return;
  openGroupId = null;
  for (const listener of [...listeners]) listener();
}

export function useOrchestrationBoardGroup(): string | null {
  return useSyncExternalStore(
    (onChange) => {
      listeners.add(onChange);
      return () => listeners.delete(onChange);
    },
    () => openGroupId,
    () => null,
  );
}
