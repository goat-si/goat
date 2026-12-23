// Lines a person loaded by scrolling back stay in memory while they read: the live window is not cut under a reader. Once the
// last timeline of the thread goes away at its live end nobody reads them any more, and a thread that keeps running in the
// background would otherwise grow without a limit. A reader who left inside the history keeps them, and so the place, for a
// while: an idle reclaim pass drops them once the reader is long gone, or at once when the machine runs low on memory.
import { useEffect } from "react";
import { readTimelinePosition, rememberTimelinePosition } from "../components/chat/timelineScrollAnchoring.ts";
import type { HostClient } from "../host/client.ts";
import { registerIdleReclaimer } from "../lib/idleMemoryReclaim.ts";

/** How long the history of a thread nobody shows waits for its reader to come back. */
export const OLDER_LINES_AWAY_MS = 5 * 60_000;

type OlderLinesClient = Pick<HostClient, "releaseOlderLines">;
interface LeftBehind {
  readonly client: WeakRef<OlderLinesClient>;
  readonly threadId: string;
  readonly leftAt: number;
}

const readers = new Map<string, number>();
/** Threads whose loaded history outlived their last timeline. */
const leftBehind = new Map<string, LeftBehind>();

registerIdleReclaimer(({ now, reason }) => {
  for (const [threadKey, { client, threadId, leftAt }] of [...leftBehind]) {
    if (reason !== "memory-watchdog" && now - leftAt < OLDER_LINES_AWAY_MS) continue;
    const result = client.deref()?.releaseOlderLines(threadId);
    // A page is on its way: the next pass asks again.
    if (result === "loading") continue;
    leftBehind.delete(threadKey);
    // The row the reader left at may be gone, and its offset means nothing in the shorter list: the thread opens at its end.
    const position = readTimelinePosition(threadKey);
    if (result === "released" && position?.atEnd === false) rememberTimelinePosition(threadKey, { ...position, atEnd: true }, true);
  }
});

/** Counts one mounted timeline of the thread; the returned function takes it off. */
export function trackOlderLinesReader(client: OlderLinesClient, threadId: string, threadKey: string): () => void {
  readers.set(threadKey, (readers.get(threadKey) ?? 0) + 1);
  leftBehind.delete(threadKey);
  return () => {
    const left = (readers.get(threadKey) ?? 1) - 1;
    if (left > 0) readers.set(threadKey, left);
    else readers.delete(threadKey);
    // After this commit: the timeline remembers its last position as it goes, and the thread may be mounted again at once.
    queueMicrotask(() => {
      if (readers.has(threadKey)) return;
      if (readTimelinePosition(threadKey)?.atEnd !== false && client.releaseOlderLines(threadId) !== "loading") return;
      leftBehind.set(threadKey, { client: new WeakRef(client), threadId, leftAt: Date.now() });
    });
  };
}

export function useOlderLinesReader(client: HostClient | null, threadId: string, threadKey: string): void {
  // ratchet-allow react-effect-hooks -- counts the mounted timelines of a thread so the host client can drop loaded history after the last one
  useEffect(() => (client ? trackOlderLinesReader(client, threadId, threadKey) : undefined), [client, threadId, threadKey]);
}
