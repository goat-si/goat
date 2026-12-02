import type { MachineRef } from "@goat2/contracts-rs";

// ':' is forbidden in local store thread IDs. JSON encodes both parts without delimiter collisions.
const REMOTE_PREFIX = ":remote:";
export function threadKey(threadId: string, machine?: Pick<MachineRef, "nodeId"> | null): string {
  return machine ? REMOTE_PREFIX + JSON.stringify([machine.nodeId, threadId]) : threadId;
}

export function threadKeyParts(key: string): { nodeId: string; threadId: string } | null {
  if (!key.startsWith(REMOTE_PREFIX)) return null;
  try {
    const parts: unknown = JSON.parse(key.slice(REMOTE_PREFIX.length));
    if (Array.isArray(parts) && parts.length === 2 && typeof parts[0] === "string" && typeof parts[1] === "string") {
      return { nodeId: parts[0], threadId: parts[1] };
    }
  } catch { /* Not a remote key. */ }
  return null;
}

/**
 * The card for a thread id that may be a raw remote id (surfaces such as the timeline and Changes get card.id): the
 * store keys remote cards by machine (threadKey), so a miss on the raw id falls back to the remote card with that id.
 * A remote thread must never be mistaken for a local one (rollback and diffs would hit this host).
 */
export function findThreadCard<C extends { readonly id: string; readonly machine?: unknown }>(
  cards: Readonly<Record<string, C>>,
  threadId: string,
): C | null {
  const direct = cards[threadId];
  if (direct) return direct;
  if (threadId.startsWith(REMOTE_PREFIX)) return null;
  for (const key in cards) {
    const card = cards[key];
    if (card && card.id === threadId && card.machine != null) return card;
  }
  return null;
}
