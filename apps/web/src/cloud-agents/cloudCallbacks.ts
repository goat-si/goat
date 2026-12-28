// Every callback of the thread sidebar passes here, so a cloud session's row reaches no host command. What a person does with the row is
// kept on the device (cloudMarks.ts). A session cannot be deleted from here, so its row is put away instead.
import type { ThreadSidebarListProps } from "../sidebar/ThreadSidebarList.tsx";
import { cloudRefOfRow } from "../ui-state/rowPlace.ts";
import { cloudSessionKey, type CloudSessionRef } from "../ui-state/uiState.ts";
import { markCloudSession, visitCloudSession, type CloudMarks } from "./cloudMarks.ts";

type Callbacks = Pick<ThreadSidebarListProps,
  "onOpenThread" | "onMarkThreadsRead" | "onMarkUnread" | "onPin" | "onUnpin" | "onReorderPinned" | "onRename" | "onSettle" | "onUnsettle" | "onSnooze" | "onUnsnooze" |
  "onSetAutoSettle" | "onArchive" | "onRegenerateTitle" | "onDelete">;

export function cloudCallbacks(props: Callbacks, act: { readonly open: (ref: CloudSessionRef) => void; readonly putAway: (key: string) => void }): Callbacks {
  const keyOf = (rowKey: string) => { const ref = cloudRefOfRow(rowKey); return ref && cloudSessionKey(ref); };
  const now = () => new Date().toISOString();
  /** A cloud row takes the marks, and any other row its own callback. */
  const marked = <A extends readonly unknown[]>(run: (threadId: string, ...rest: A) => void, marks: (...rest: A) => CloudMarks | null) => (threadId: string, ...rest: A) => {
    const key = keyOf(threadId);
    if (key === null) return run(threadId, ...rest);
    const patch = marks(...rest);
    if (patch) markCloudSession(key, patch);
  };
  const away = (run: (threadId: string) => void) => (threadId: string) => {
    const key = keyOf(threadId);
    if (key === null) run(threadId);
    else act.putAway(key);
  };
  return {
    onOpenThread: (threadId) => {
      const ref = cloudRefOfRow(threadId);
      if (ref) act.open(ref);
      else props.onOpenThread(threadId);
    },
    onMarkThreadsRead: async (keys) => {
      const threads: string[] = [];
      for (const rowKey of keys) {
        const key = keyOf(rowKey);
        if (key === null) threads.push(rowKey);
        else visitCloudSession(key);
      }
      return threads.length > 0 || keys.length === 0 ? props.onMarkThreadsRead(threads) : new Set();
    },
    onReorderPinned: async (threadId, pinOrderKey) => {
      const key = keyOf(threadId);
      if (key === null) return props.onReorderPinned(threadId, pinOrderKey);
      markCloudSession(key, { pinOrderKey });
      return true;
    },
    onMarkUnread: marked((threadId) => props.onMarkUnread?.(threadId), () => ({ unread: true })),
    onPin: marked(props.onPin, (pinOrderKey) => ({ pinnedAt: now(), pinOrderKey })),
    onUnpin: marked(props.onUnpin, () => ({ pinnedAt: null, pinOrderKey: null })),
    onRename: marked(props.onRename, (title) => ({ title })),
    onSettle: marked(props.onSettle, () => ({ settledOverride: "settled", settledAt: now(), visitedAt: now(), unread: false })),
    onUnsettle: marked(props.onUnsettle, () => ({ settledOverride: "active", settledAt: null, archivedAt: null })),
    onSnooze: marked(props.onSnooze, (snoozedUntil) => ({ snoozedUntil, snoozedAt: now() })),
    onUnsnooze: marked(props.onUnsnooze, () => ({ snoozedUntil: null, snoozedAt: null })),
    onSetAutoSettle: marked(props.onSetAutoSettle, () => null),
    onRegenerateTitle: marked(props.onRegenerateTitle, () => null),
    onArchive: away(props.onArchive), onDelete: away(props.onDelete),
  };
}
