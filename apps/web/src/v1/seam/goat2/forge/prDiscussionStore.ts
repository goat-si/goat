import type { ForgePort } from "./forgePort.ts";

export type DiscussionSnapshot = {
  readonly pending: boolean;
  readonly uncertain: boolean;
  readonly message: string | null;
  readonly unavailable: ReadonlyArray<string>;
  readonly drafts: Readonly<Record<string, string>>;
};
const EMPTY: DiscussionSnapshot = { pending: false, uncertain: false, message: null, unavailable: [], drafts: {} };
type Store = { entries: Map<string, DiscussionSnapshot>; listeners: Set<() => void> };
const stores = new WeakMap<ForgePort, Store>();

export function discussionStore(port: ForgePort) {
  let store = stores.get(port);
  if (!store) { store = { entries: new Map(), listeners: new Set() }; stores.set(port, store); }
  const state = store;
  return {
    get: (key: string): DiscussionSnapshot => state.entries.get(key) ?? EMPTY,
    subscribe: (listener: () => void) => { state.listeners.add(listener); return () => { state.listeners.delete(listener); }; },
    update: (key: string, change: (current: DiscussionSnapshot) => DiscussionSnapshot) => {
      const next = change(state.entries.get(key) ?? EMPTY);
      if (!next.pending && !next.uncertain && !next.message && !next.unavailable.length && !Object.keys(next.drafts).length) state.entries.delete(key);
      else state.entries.set(key, next);
      for (const listener of state.listeners) listener();
    },
  };
}

export function withoutSubmittedDraft(snapshot: DiscussionSnapshot, key: string, submitted: string | undefined): DiscussionSnapshot {
  if (submitted === undefined || snapshot.drafts[key] !== submitted) return snapshot;
  const drafts = { ...snapshot.drafts }; delete drafts[key];
  return { ...snapshot, drafts };
}
