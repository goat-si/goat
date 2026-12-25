// Which thread's right panel is on screen around this content. A Side Chat, an agent's transcript and other content drawn
// inside a panel run in their own thread, but only the panel's thread has a mounted panel: a tab written to any other key
// is a click that does nothing. Openers read their destination here and keep their own thread for what they look up.
import { createContext, use } from "react";
import { ThreadId, type ScopedThreadRef } from "@goat2/contracts";

/** The panel thread's store key; null where nothing says (the content's own thread then holds the panel). A string, so
 * the value stays equal while a composer or a stream re-renders its provider. */
export const PanelThreadContext = createContext<string | null>(null);

/** The panel thread for content of this thread; null when the content names no thread. */
export function usePanelThreadId(threadId: string | null): string | null {
  const panel = use(PanelThreadContext);
  return threadId === null ? null : (panel ?? threadId);
}

/** usePanelThreadId for a scoped ref; content without a thread ref stays without one. */
export function usePanelThreadRef<T extends ScopedThreadRef | null | undefined>(threadRef: T): T {
  const panel = use(PanelThreadContext);
  if (!threadRef || panel === null || panel === threadRef.threadId) return threadRef;
  return { ...threadRef, threadId: ThreadId.make(panel) };
}
