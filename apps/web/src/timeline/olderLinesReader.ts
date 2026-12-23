// Lines a person loaded by scrolling back stay in memory while they read: the live window is not cut under a reader. Once the
// last timeline of the thread goes away at its live end nobody reads them any more, and a thread that keeps running in the
// background would otherwise grow without a limit. A reader who left inside the history keeps them, and so the place.
import { useEffect } from "react";
import { readTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import type { HostClient } from "../host/client.ts";

const readers = new Map<string, number>();

/** Counts one mounted timeline of the thread; the returned function takes it off. */
export function trackOlderLinesReader(client: Pick<HostClient, "releaseOlderLines">, threadId: string, threadKey: string): () => void {
  readers.set(threadKey, (readers.get(threadKey) ?? 0) + 1);
  return () => {
    const left = (readers.get(threadKey) ?? 1) - 1;
    if (left > 0) readers.set(threadKey, left);
    else readers.delete(threadKey);
    // After this commit: the timeline remembers its last position as it goes, and the thread may be mounted again at once.
    queueMicrotask(() => {
      if (readers.has(threadKey) || readTimelinePosition(threadKey)?.atEnd === false) return;
      client.releaseOlderLines(threadId);
    });
  };
}

export function useOlderLinesReader(client: HostClient | null, threadId: string, threadKey: string): void {
  // ratchet-allow react-effect-hooks -- counts the mounted timelines of a thread so the host client can drop loaded history after the last one
  useEffect(() => (client ? trackOlderLinesReader(client, threadId, threadKey) : undefined), [client, threadId, threadKey]);
}
