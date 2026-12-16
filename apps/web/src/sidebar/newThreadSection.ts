import { useSyncExternalStore } from "react";
import { changeTopSections } from "./topSections.ts";

// #6109: the top section whose + opened the new-thread composer. The started thread joins it; the draft's own project
// and folder stay as the person picks them. Kept in memory for this window only.
let pending: string | null = null;
const listeners = new Set<() => void>();

export function readPendingTopSection(): string | null {
  return pending;
}
export function setPendingTopSection(id: string | null) {
  if (pending === id) return;
  pending = id;
  for (const listener of listeners) listener();
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
/** After start_thread succeeded: the started thread's sidebar key (machine-scoped for a remote start) joins the
 * section that was pending when the person sent. A section deleted meanwhile is ignored by changeTopSections. */
export function joinStartedThread(sectionId: string | null, key: string) {
  if (sectionId === null) return;
  changeTopSections({ type: "add", id: sectionId, member: key });
  if (pending === sectionId) setPendingTopSection(null);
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
