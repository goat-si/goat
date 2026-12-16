import { useSyncExternalStore } from "react";

// #6109: the top section whose + opened the new-thread composer. The started thread joins it; the draft's own project
// and folder stay as the person picks them. Kept in memory for this window only. Each pick is its own object, so a start
// that was sent for an earlier pick never clears a later one.
export interface PendingTopSection { readonly id: string; readonly title: string }
let pending: PendingTopSection | null = null;
const listeners = new Set<() => void>();

export function readPendingTopSection(): string | null {
  return pending?.id ?? null;
}
function readPendingPick(): PendingTopSection | null {
  return pending;
}
/** The pick a send carries: read before start_thread, handed back to joinStartedThread when it succeeds. */
export function pendingTopSectionForStart(): PendingTopSection | null {
  return pending;
}
/** A section's + picks it (its title is what the composer's banner names); null drops the pick. */
export function setPendingTopSection(section: { readonly id: string; readonly title: string } | null) {
  pending = section === null ? null : { id: section.id, title: section.title };
  for (const listener of listeners) listener();
}
function subscribe(listener: () => void) {
  listeners.add(listener);
  return () => { listeners.delete(listener); };
}
// The sections store (topSections.ts, loaded with the sidebar that sets every pick) registers how a started thread joins
// its section, so the thread view that starts it never loads that store.
let join: ((sectionId: string, key: string) => void) | null = null;
export function setTopSectionJoin(next: (sectionId: string, key: string) => void) {
  join = next;
}

/** After start_thread succeeded: the started thread's sidebar key (machine-scoped for a remote start) joins the
 * section that was pending when the person sent. A section deleted meanwhile is ignored by the store. */
export function joinStartedThread(section: PendingTopSection | null, key: string) {
  if (section === null) return;
  if (pending === section) setPendingTopSection(null);
  join?.(section.id, key);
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
export function usePendingTopSectionInComposer(): PendingTopSection | null {
  return useSyncExternalStore(subscribeFromComposer, readPendingPick, readPendingPick);
}
