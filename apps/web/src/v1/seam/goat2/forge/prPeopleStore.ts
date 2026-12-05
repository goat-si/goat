import type { PullRequestLabelCandidateList, PullRequestReviewerCandidateList } from "@goat2/contracts-rs";
import type { ForgePort } from "./forgePort.ts";

export type LabelAttempt = { readonly name: string; readonly applied: boolean; readonly id: string };
export type PeopleSnapshot = {
  readonly reviewers: PullRequestReviewerCandidateList | null;
  readonly reviewerLoading: boolean; readonly reviewerError: string | null;
  readonly searchQuery: string | null; readonly search: PullRequestReviewerCandidateList | null; readonly searchLoading: boolean; readonly searchError: string | null;
  readonly labels: PullRequestLabelCandidateList | null; readonly labelLoading: boolean; readonly labelError: string | null;
  readonly overlays: Readonly<Record<string, boolean>>; readonly queue: ReadonlyArray<LabelAttempt>;
  readonly running: boolean; readonly uncertain: boolean; readonly reviewerUnavailable: boolean; readonly labelUnavailable: boolean; readonly message: string | null;
};
const EMPTY: PeopleSnapshot = { reviewers: null, reviewerLoading: false, reviewerError: null, searchQuery: null, search: null, searchLoading: false, searchError: null, labels: null, labelLoading: false, labelError: null, overlays: {}, queue: [], running: false, uncertain: false, reviewerUnavailable: false, labelUnavailable: false, message: null };
type Entry = { snapshot: PeopleSnapshot; reviewerRead: number; searchRead: number; labelRead: number };
type Store = { entries: Map<string, Entry>; listeners: Map<string, Set<() => void>> };
const stores = new WeakMap<ForgePort, Store>();
export function peopleStore(port: ForgePort) {
  let found = stores.get(port);
  if (!found) { found = { entries: new Map(), listeners: new Map() }; stores.set(port, found); }
  const store = found;
  const entry = (key: string) => {
    let current = store.entries.get(key);
    if (!current) {
      if (store.entries.size >= 128) for (const [oldKey, old] of store.entries) {
        const value = old.snapshot;
        if (!store.listeners.has(oldKey) && !value.running && !value.reviewerLoading && !value.searchLoading && !value.labelLoading && !value.queue.length && !Object.keys(value.overlays).length && !value.uncertain && !value.reviewerUnavailable && !value.labelUnavailable && !value.message && !value.labelError && !value.reviewerError && !value.searchError) { store.entries.delete(oldKey); break; }
      }
      current = { snapshot: EMPTY, reviewerRead: 0, searchRead: 0, labelRead: 0 }; store.entries.set(key, current);
    }
    return current;
  };
  return {
    get: (key: string) => entry(key).snapshot,
    subscribe: (key: string, listener: () => void) => { const listeners = store.listeners.get(key) ?? new Set(); listeners.add(listener); store.listeners.set(key, listeners); return () => { listeners.delete(listener); if (!listeners.size) store.listeners.delete(key); }; },
    update: (key: string, change: (current: PeopleSnapshot) => PeopleSnapshot) => { const current = entry(key); current.snapshot = change(current.snapshot); for (const listener of store.listeners.get(key) ?? []) listener(); },
    nextRead: (key: string, kind: "reviewerRead" | "searchRead" | "labelRead") => ++entry(key)[kind],
    isCurrentRead: (key: string, kind: "reviewerRead" | "searchRead" | "labelRead", token: number) => entry(key)[kind] === token,
  };
}
