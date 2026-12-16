import { useSyncExternalStore } from "react";
import { changeTopSections } from "./topSections.ts";

// #6109: the top section whose + opened the new-thread composer. The started thread joins it; the draft's own project
// and folder stay as the person picks them. Kept in memory for this window only. Each pick is its own object, so a start
// that was sent for an earlier pick never clears a later one.
export interface PendingTopSection { readonly id: string }
let pending: PendingTopSection | null = null;
const listeners = new Set<() => void>();

export function readPendingTopSection(): string | null {
  return pending?.id ?? null;
}
/** The pick a send carries: read before start_thread, handed back to joinStartedThread when it succeeds. */
export function pendingTopSectionForStart(): PendingTopSection | null {
  return pending;
}
export function setPendingTopSection(id: string | null) {
  const before = readPendingTopSection();
  pending = id === null ? null : { id };
  if (before !== id) for (const listener of listeners) listener();
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
/** After start_thread succeeded: the started thread's sidebar key (machine-scoped for a remote start) joins the
 * section that was pending when the person sent. A section deleted meanwhile is ignored by changeTopSections. */
export function joinStartedThread(section: PendingTopSection | null, key: string) {
  if (section === null) return;
  changeTopSections({ type: "add", id: section.id, member: key });
  if (pending === section) setPendingTopSection(null);
}

// The new-thread composer's banner reads the pending section through this subscription, so its lifetime is the
// composer's: the last unsubscribe (leaving the composer) forgets the section. StrictMode's synchronous unsubscribe and
// resubscribe net out before the microtask runs, so only a real leave clears it.
let composers = 0;
function subscribeFromComposer(listener: () => void) {
  composers += 1;
  const stop = subscribe(listener);
  return () => {
    stop();
    composers -= 1;
    queueMicrotask(() => { if (composers === 0) setPendingTopSection(null); });
  };
}
export function usePendingTopSectionInComposer(): string | null {
  return useSyncExternalStore(subscribeFromComposer, readPendingTopSection, readPendingTopSection);
}
