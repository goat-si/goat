import { decodeRemoteMachineThreadId, type ThreadsTabFilter } from "@goat2/client";
import type { EnvironmentId } from "@goat2/contracts";
import { useSyncExternalStore } from "react";

import { remoteMachineKey } from "../../lib/fleetMachineKey";

type PhoneThreadsFilter = Extract<ThreadsTabFilter, "all" | "terminals">;

// Leaving the phone tab and coming back keeps the selected view for this session.
let current: PhoneThreadsFilter = "all";
const listeners = new Set<() => void>();

export function setThreadsTabFilter(next: PhoneThreadsFilter): void {
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function useThreadsTabFilter(): PhoneThreadsFilter {
  return useSyncExternalStore(
    (listener) => {
      listeners.add(listener);
      return () => {
        listeners.delete(listener);
      };
    },
    () => current,
    () => "all" as const,
  );
}

/** Several machines can share one paired environment. Match the same fleet keys as thread rows. */
export function terminalMatchesMachine(
  selected: EnvironmentId | null,
  environmentId: EnvironmentId,
  threadId: string,
): boolean {
  if (selected === null) return true;
  const remote = decodeRemoteMachineThreadId(threadId);
  return selected === (remote ? remoteMachineKey(environmentId, remote.nodeId) : environmentId);
}

export function resetThreadsTabFilterForTests(): void {
  current = "all";
}
