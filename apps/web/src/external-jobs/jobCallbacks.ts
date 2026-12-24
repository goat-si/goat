// Every callback of the thread sidebar passes here, so a job's row can reach no thread command: opening it opens the job, reading it
// marks the job read in one call, and anything else a thread could do is dropped.
import type { ThreadSidebarListProps } from "../sidebar/ThreadSidebarList.tsx";
import type { JobsHost } from "./jobsStore.ts";
import { jobIdOfCard } from "./model.ts";

type Callbacks = Pick<ThreadSidebarListProps,
  "onOpenThread" | "onOpenJob" | "onMarkRead" | "onMarkUnread" | "onPin" | "onUnpin" | "onReorderPinned" | "onRename" | "onSettle" | "onUnsettle" | "onSnooze" | "onUnsnooze" |
  "onSetAutoSettle" | "onArchive" | "onRegenerateTitle" | "onDelete">;

export function jobCallbacks(client: JobsHost, props: Callbacks): Omit<Callbacks, "onOpenJob"> {
  const threadOnly = <A extends readonly unknown[]>(run: (threadId: string, ...rest: A) => void) => (threadId: string, ...rest: A) => {
    if (jobIdOfCard(threadId) === null) run(threadId, ...rest);
  };
  return {
    onOpenThread: (threadId) => {
      const jobId = jobIdOfCard(threadId);
      if (jobId === null) props.onOpenThread(threadId);
      else props.onOpenJob?.(jobId);
    },
    onMarkRead: async (threadId) => {
      const jobId = jobIdOfCard(threadId);
      return jobId === null ? props.onMarkRead(threadId) : (await import("./jobActions.ts")).markJobRead(client, jobId);
    },
    onReorderPinned: async (threadId, orderKey) => jobIdOfCard(threadId) === null && props.onReorderPinned(threadId, orderKey),
    onMarkUnread: props.onMarkUnread && threadOnly(props.onMarkUnread),
    onPin: threadOnly(props.onPin), onUnpin: threadOnly(props.onUnpin), onRename: threadOnly(props.onRename),
    onSettle: threadOnly(props.onSettle), onUnsettle: threadOnly(props.onUnsettle), onSnooze: threadOnly(props.onSnooze), onUnsnooze: threadOnly(props.onUnsnooze),
    onSetAutoSettle: threadOnly(props.onSetAutoSettle), onArchive: threadOnly(props.onArchive), onRegenerateTitle: threadOnly(props.onRegenerateTitle), onDelete: threadOnly(props.onDelete),
  };
}
