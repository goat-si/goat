// The open "Delete finished threads below" dialog, outside React: the row menu and the palette both open it, and it mounts at the
// app's root. Everything else about it is its own chunk (threadCleanup.ts, ThreadCleanupDialog.tsx).
import { useSyncExternalStore } from "react";
import type { ThreadCleanup } from "./threadCleanup.ts";

let open: ThreadCleanup | null = null;
const listeners = new Set<() => void>();

export function showThreadCleanup(next: ThreadCleanup | null): void {
  if (open !== next) open?.close();
  open = next;
  for (const listener of [...listeners]) listener();
}

export function useOpenThreadCleanup(): ThreadCleanup | null {
  return useSyncExternalStore(
    (listener) => { listeners.add(listener); return () => { listeners.delete(listener); }; },
    () => open,
    () => null,
  );
}

interface Card {
  readonly id: string;
  readonly machine?: { readonly nodeId: string } | null | undefined;
  readonly parent: { readonly threadId: string } | null;
  readonly launchedBy?: { readonly threadId: string; readonly environmentId?: string | null | undefined } | null | undefined;
  readonly children?: { readonly running?: number; readonly total?: number } | null | undefined;
}

/** Whether a worker or launched thread of the same machine belongs to this one. Archived ones are not loaded here, so the
 * host's own count answers first. */
export function hasThreadsBelow(card: Card, cards: Readonly<Record<string, Card>>): boolean {
  if ((card.children?.total ?? 0) > 0) return true;
  const node = card.machine?.nodeId;
  return Object.values(cards).some((other) => {
    if (other.machine?.nodeId !== node) return false;
    if (other.parent) return other.parent.threadId === card.id;
    const from = other.launchedBy;
    return from?.threadId === card.id && (from.environmentId == null || from.environmentId === node);
  });
}
