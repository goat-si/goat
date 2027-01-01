// Notices that a browser handoff the agent asked for has ended, so the person's explicit takeover of its tabs ends too.
// The host client wakes this on every change, streamed text included, and a page holds the transcript of every running
// thread: a thread is read again only when its log changed.
import { deriveThreadCached } from "../host/HostProvider.tsx";
import { deriveThread, type ThreadView } from "../host/store.ts";

interface ReadThread {
  readonly lines: ThreadView["lines"];
  readonly checkpointFold: ThreadView["checkpointFold"];
  readonly open: boolean;
}

const threadHasOpenHandoff = (view: ThreadView): boolean =>
  deriveThreadCached(view).openRequests.some((request) => request.kind === "handoff");

/** The open handoff that handing a tab back answers. Never a CAPTCHA: its own card asks the host to look at the page. */
export function handBackRequest(view: ThreadView | undefined) {
  return deriveThread(view).openRequests.find((request) => request.kind === "handoff" && request.handoff?.need !== "captcha");
}

/**
 * Returns the function to call with the page's threads on every change. onEnded is called for a thread whose open
 * handoff was answered, and for every thread that left the page (its takeover cannot be answered here any more).
 */
export function createHandoffCompletionWatch(
  onEnded: (threadId: string) => void,
  hasOpenHandoff: (view: ThreadView) => boolean = threadHasOpenHandoff,
): (threads: Readonly<Record<string, ThreadView>>) => void {
  const read = new Map<string, ReadThread>();
  let last: Readonly<Record<string, ThreadView>> | null = null;
  return (threads) => {
    if (threads === last) return;
    last = threads;
    for (const [threadId, view] of Object.entries(threads)) {
      const before = read.get(threadId);
      if (before !== undefined && before.lines === view.lines && before.checkpointFold === view.checkpointFold) continue;
      const open = hasOpenHandoff(view);
      read.set(threadId, { lines: view.lines, checkpointFold: view.checkpointFold, open });
      if (before?.open === true && !open) onEnded(threadId);
    }
    for (const threadId of [...read.keys()]) {
      if (threadId in threads) continue;
      read.delete(threadId);
      onEnded(threadId);
    }
  };
}
