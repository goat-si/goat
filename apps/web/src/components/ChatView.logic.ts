import { ProjectId } from "@goat2/contracts";
import * as Schema from "effect/Schema";

export const MAX_HIDDEN_MOUNTED_TERMINAL_THREADS = 3;
/** Keep active terminals beyond the usual limit because remounting replays their history
 * and loses the scroll position. */
export const MAX_HIDDEN_MOUNTED_ACTIVE_TERMINAL_THREADS = 10;

export const LAST_INVOKED_SCRIPT_BY_PROJECT_KEY = "goat:last-invoked-script-by-project";
export const LastInvokedScriptByProjectSchema = Schema.Record(ProjectId, Schema.String);

export function reconcileMountedTerminalThreadIds(input: {
  currentThreadIds: ReadonlyArray<string>;
  openThreadIds: ReadonlyArray<string>;
  activeThreadId: string | null;
  activeThreadTerminalOpen: boolean;
  maxHiddenThreadCount?: number;
  /** Hidden threads that stay mounted past maxHiddenThreadCount (running or typed-into terminals). */
  protectedThreadIds?: ReadonlySet<string>;
  maxHiddenProtectedThreadCount?: number;
}): string[] {
  const openThreadIdSet = new Set(input.openThreadIds);
  const hiddenThreadIds = input.currentThreadIds.filter(
    (threadId) => threadId !== input.activeThreadId && openThreadIdSet.has(threadId),
  );
  const activeMounted = Boolean(input.activeThreadId && input.activeThreadTerminalOpen);
  const maxHiddenThreadCount = Math.max(
    0,
    (input.maxHiddenThreadCount ?? MAX_HIDDEN_MOUNTED_TERMINAL_THREADS) - Number(activeMounted),
  );
  // The most recent hidden threads stay; of the older ones, the protected ones stay while the total is under the
  // protected ceiling (the newest of them first). Mount order is kept.
  const recentFrom = Math.max(0, hiddenThreadIds.length - maxHiddenThreadCount);
  const ceiling = Math.max(0, (input.maxHiddenProtectedThreadCount ?? MAX_HIDDEN_MOUNTED_ACTIVE_TERMINAL_THREADS) - Number(activeMounted));
  const olderProtected = hiddenThreadIds.slice(0, recentFrom).filter((threadId) => input.protectedThreadIds?.has(threadId));
  const keptOlder = new Set(olderProtected.slice(Math.max(0, olderProtected.length - Math.max(0, ceiling - (hiddenThreadIds.length - recentFrom)))));
  const nextThreadIds = hiddenThreadIds.filter((threadId, index) => index >= recentFrom || keptOlder.has(threadId));

  if (
    input.activeThreadId &&
    input.activeThreadTerminalOpen &&
    !nextThreadIds.includes(input.activeThreadId)
  ) {
    nextThreadIds.push(input.activeThreadId);
  }

  return nextThreadIds;
}
