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
