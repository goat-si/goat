import { create } from "zustand";

/**
 * Browser tabs this app session has shown (their guest may start), the latest request to show each one, and the ones
 * whose guest sleeps to save memory. Keyed by runtime tab id; app start = none. A sleeping tab wakes when shown again.
 */
export const useShownBrowserTabs = create<{
  readonly shown: ReadonlySet<string>;
  readonly requests: ReadonlyMap<string, { version: number; at: number }>;
  readonly hibernated: ReadonlySet<string>;
}>()(() => ({ shown: new Set<string>(), requests: new Map(), hibernated: new Set() }));

/** Runtime tab ids of the browser tabs whose guest sleeps right now. */
export function useSleepingBrowserTabIds(): ReadonlySet<string> {
  return useShownBrowserTabs((state) => state.hibernated);
}
