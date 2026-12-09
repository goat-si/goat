// Shared hook subscribing to a thread's active desktop Computer Use agent cursor.
// Filters out browser tab cursors and resting/hidden phases via isDesktopComputerUseCursor.
import { useSyncExternalStore } from "react";
import type { AgentCursorPhase } from "@goat2/contracts-rs";
import { isDesktopComputerUseCursor } from "./agentCursor.ts";
import type { HostClient } from "./client.ts";

export interface DesktopCursorStatus {
  readonly targetId: string;
  readonly phase: AgentCursorPhase;
  readonly needsYou: boolean;
  readonly label: string | null;
}

const NOOP_CURSOR_UNSUBSCRIBE = () => {};
const NOOP_CURSOR_SUBSCRIBE = () => NOOP_CURSOR_UNSUBSCRIBE;

interface ThreadCursorSubscriptionEntry {
  readonly subscribe: (listener: () => void) => () => void;
  last: DesktopCursorStatus | null;
}

const desktopCursorEntries = new WeakMap<HostClient, Map<string, ThreadCursorSubscriptionEntry>>();

function getDesktopCursorEntry(client: HostClient, threadId: string): ThreadCursorSubscriptionEntry {
  let byThread = desktopCursorEntries.get(client);
  if (!byThread) {
    byThread = new Map();
    desktopCursorEntries.set(client, byThread);
  }
  let entry = byThread.get(threadId);
  if (!entry) {
    entry = {
      subscribe: (listener: () => void) => client.subscribeThreadAgentCursor(threadId, listener),
      last: null,
    };
    byThread.set(threadId, entry);
  }
  return entry;
}

// Outside the hook: the read keeps the last status on the shared entry, a write React Compiler does not allow in a hook.
function readDesktopCursor(
  client: HostClient,
  threadId: string | null,
  entry: ThreadCursorSubscriptionEntry | null,
): DesktopCursorStatus | null {
  if (!threadId || !entry) return null;
  const raw =
    typeof client.getThreadDesktopAgentCursor === "function"
      ? client.getThreadDesktopAgentCursor(threadId)
      : client.getThreadAgentCursor(threadId);
  if (!raw || !isDesktopComputerUseCursor(raw)) {
    entry.last = null;
    return null;
  }
  const next: DesktopCursorStatus = {
    targetId: raw.identity.targetId,
    phase: raw.phase,
    needsYou: raw.needsYou === true,
    label: raw.label ?? null,
  };
  const prev = entry.last;
  if (
    prev !== null &&
    prev.targetId === next.targetId &&
    prev.phase === next.phase &&
    prev.needsYou === next.needsYou &&
    prev.label === next.label
  ) {
    return prev;
  }
  entry.last = next;
  return next;
}

export function useDesktopAgentCursor(client: HostClient, threadId: string | null): DesktopCursorStatus | null {
  const entry = threadId ? getDesktopCursorEntry(client, threadId) : null;

  const read = () => readDesktopCursor(client, threadId, entry);

  return useSyncExternalStore(entry ? entry.subscribe : NOOP_CURSOR_SUBSCRIBE, read, () => null);
}
