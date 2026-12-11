import { decodeRemoteMachineThreadId } from "@goat2/client";
import type { EnvironmentId, ThreadId } from "@goat2/contracts";
import { isRemoteMachineThread } from "../fleet/threadMachine";

export function parseSideChatCommand(text: string): { prompt: string } | null {
  const match = /^\/(?:side|btw)(?:\s+([\s\S]*))?$/i.exec(text.trim());
  return match ? { prompt: match[1]?.trim() ?? "" } : null;
}

/**
 * A remote machine thread can start or open a side chat only when the paired host advertises
 * `host_status.remoteSideChatFork` and the thread is addressed by a valid machine-scoped id.
 */
export function remoteSideChatAllowed(input: {
  readonly remote: boolean;
  readonly threadId: string;
  readonly remoteSideChatSupported: boolean;
}): boolean {
  return (
    !input.remote ||
    (input.remoteSideChatSupported && decodeRemoteMachineThreadId(input.threadId) !== null)
  );
}

/**
 * Returns the parent threadId to look up for a side chat only when its machine scope matches the
 * side chat's own machine scope (both local, or both the exact same remote nodeId). Prevents a
 * stale or unscoped `sideChatOf` on a remote thread from binding to a local thread with the same id.
 */
export function scopedSideChatParentId(thread: {
  readonly environmentId: EnvironmentId;
  readonly id: string;
  readonly sideChatOf?: ThreadId | null;
  readonly source?: { readonly remoteMachine?: { readonly nodeId: string } };
}): ThreadId | null {
  if (thread.sideChatOf == null) return null;
  const parentNodeId = decodeRemoteMachineThreadId(thread.sideChatOf)?.nodeId ?? null;
  if (isRemoteMachineThread(thread)) {
    const threadNodeId = decodeRemoteMachineThreadId(thread.id)?.nodeId ?? null;
    if (threadNodeId === null || parentNodeId !== threadNodeId) return null;
    return thread.sideChatOf;
  }
  if (parentNodeId !== null) return null;
  return thread.sideChatOf;
}

export function findSideChat<
  T extends {
    readonly id: string;
    readonly environmentId: string;
    readonly sideChatOf?: string | null;
    readonly archivedAt: string | null;
    readonly deletedAt: string | null;
    readonly createdAt: string;
  },
>(threads: ReadonlyArray<T>, environmentId: string, parentId: string): T | null {
  const parentNodeId = decodeRemoteMachineThreadId(parentId)?.nodeId ?? null;
  let newest: T | null = null;
  for (const thread of threads) {
    if (
      thread.environmentId !== environmentId ||
      thread.sideChatOf !== parentId ||
      thread.archivedAt !== null ||
      thread.deletedAt !== null
    )
      continue;
    const threadNodeId = decodeRemoteMachineThreadId(thread.id)?.nodeId ?? null;
    if (threadNodeId !== parentNodeId) continue;
    if (newest === null || thread.createdAt > newest.createdAt) newest = thread;
  }
  return newest;
}
