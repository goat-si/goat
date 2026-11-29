// Seam (lane F, owner new-thread brief part 1) for v1 apps/web/src/hooks/useHandleNewThread.ts @916b5ccc1b2: v1's handler
// opens (or reuses) a project's draft thread and routes to it (634 lines over v1's draft store and router). GOAT 2's
// new thread is one draft in thread mode, so opening a project's draft targets that draft at the project
// (seam goat2/newThreadDraft.ts); thread mode is already showing it.
import type { ScopedProjectRef } from "@goat/contracts";
import { targetNewThread } from "../goat2/newThreadDraft";

export type NewThreadHandler = (projectRef: ScopedProjectRef, options?: unknown) => Promise<void>;

const handleNewThread: NewThreadHandler = async (projectRef) => { targetNewThread(projectRef); };

export function useNewThreadHandler(): NewThreadHandler {
  return handleNewThread;
}
