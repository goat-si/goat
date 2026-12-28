// What a row of the thread sidebar opens, by the row's key: a thread, an external job or a cloud session. Every way to pick a row goes
// through here (a press, the keyboard, the command palette), so none of them takes a job or a session for a thread.
import { cloudThreadKeyParts, threadKey, threadKeyParts } from "@goat2/client";
import { cloudSessionKey, JOB_KEY_PREFIX, panelKeyOf, type CloudSessionRef, type UiState } from "./uiState.ts";

/** The cloud session of a row, or null. The list names a row of another machine by the machine too. */
export function cloudRefOfRow(rowKey: string): CloudSessionRef | null {
  const parts = cloudThreadKeyParts(threadKeyParts(rowKey)?.threadId ?? rowKey);
  return parts && { id: parts.sessionId, machine: parts.nodeId === null ? null : { nodeId: parts.nodeId, name: parts.nodeId } };
}

export const cloudRowKey = (ref: CloudSessionRef): string => threadKey(cloudSessionKey(ref), ref.machine);

/** The row of what is open now. null: New chat. */
export const openRowKey = (ui: Pick<UiState, "threadId" | "externalJobId" | "cloudSessionRef">): string | null =>
  ui.cloudSessionRef ? cloudRowKey(ui.cloudSessionRef) : panelKeyOf(ui);

export function placeOfRow(rowKey: string): Partial<UiState> {
  const cloudSessionRef = cloudRefOfRow(rowKey);
  if (cloudSessionRef) return { mode: "threads", threadId: null, cloudSessionRef, nativeAgent: null };
  if (rowKey.startsWith(JOB_KEY_PREFIX)) return { mode: "threads", threadId: null, externalJobId: rowKey.slice(JOB_KEY_PREFIX.length), nativeAgent: null };
  return { mode: "threads", threadId: rowKey, nativeAgent: null };
}
