import { ProjectId } from "@goat/contracts";
import * as Schema from "effect/Schema";

// v1 drawer retention rule, with a total of three recently mounted threads.
export const MAX_HIDDEN_MOUNTED_TERMINAL_THREADS = 3;

// P3-T project scripts: the last run script per project, verbatim from v1 components/ChatView.logic.ts:102 and :238.
export const LAST_INVOKED_SCRIPT_BY_PROJECT_KEY = "goat:last-invoked-script-by-project";
export const LastInvokedScriptByProjectSchema = Schema.Record(ProjectId, Schema.String);

export function reconcileMountedTerminalThreadIds(input: {
  currentThreadIds: ReadonlyArray<string>;
  openThreadIds: ReadonlyArray<string>;
  activeThreadId: string | null;
  activeThreadTerminalOpen: boolean;
  maxHiddenThreadCount?: number;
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
  const nextThreadIds = hiddenThreadIds.slice(Math.max(0, hiddenThreadIds.length - maxHiddenThreadCount));

  if (
    input.activeThreadId &&
    input.activeThreadTerminalOpen &&
    !nextThreadIds.includes(input.activeThreadId)
  ) {
    nextThreadIds.push(input.activeThreadId);
  }

  return nextThreadIds;
}
