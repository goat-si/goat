import type { ThreadsTabFilter } from "@goat2/client";
import { useSyncExternalStore } from "react";

import type { ThreadListV2ListItem } from "../threads/threadListV2ListItems";

/**
 * The phone Threads tab's chips (Part 7 MUX-4): All, Priority, and Terminals. The choice lives for the app session, so
 * leaving the tab and coming back keeps it.
 */
let current: ThreadsTabFilter = "all";
const listeners = new Set<() => void>();

export function setThreadsTabFilter(next: ThreadsTabFilter): void {
  if (next === current) return;
  current = next;
  for (const listener of listeners) listener();
}

export function useThreadsTabFilter(): ThreadsTabFilter {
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

/** Priority only: the Priority header and its rows, up to the next header or shelf. */
export function filterPriorityListItems(
  items: ReadonlyArray<ThreadListV2ListItem>,
): ReadonlyArray<ThreadListV2ListItem> {
  const start = items.findIndex((item) => item.type === "v2-priority-header");
  if (start < 0) return [];
  const out: ThreadListV2ListItem[] = [];
  for (let index = start; index < items.length; index += 1) {
    const item = items[index];
    if (item === undefined) break;
    if (index > start && item.type !== "v2-thread" && item.type !== "v2-pending") break;
    out.push(item);
  }
  return out;
}

export function resetThreadsTabFilterForTests(): void {
  current = "all";
}
