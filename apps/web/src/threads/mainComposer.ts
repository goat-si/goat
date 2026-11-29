// "Send to main thread" (owner, P3-T wp5b) goes out through the main thread's own composer path: the open main thread's
// composer publishes here how it sends a follow-up (its dock first, then the thread's follow-up rule) and why it could
// not send one now; the side chat's button uses both. A main thread whose composer is not on screen publishes nothing.
import { useSyncExternalStore } from "react";

export interface MainComposerSend {
  /** Why the main composer could not send a follow-up now, or null when it could. */
  readonly blocked: string | null;
  /** Sends text as the main composer would; resolves false when it did not go out (the text stays where it is). */
  readonly send: (text: string) => Promise<boolean>;
}

const byThread = new Map<string, MainComposerSend>();
const listeners = new Set<() => void>();

/** Publishes the main composer of threadId; the returned function withdraws it (an effect's cleanup). */
export function publishMainComposer(threadId: string, composer: MainComposerSend): () => void {
  byThread.set(threadId, composer);
  for (const l of listeners) l();
  return () => {
    if (byThread.get(threadId) !== composer) return;
    byThread.delete(threadId);
    for (const l of listeners) l();
  };
}

export function useMainComposer(threadId: string | null): MainComposerSend | null {
  return useSyncExternalStore((l) => { listeners.add(l); return () => { listeners.delete(l); }; },
    () => (threadId === null ? null : byThread.get(threadId) ?? null), () => null);
}
