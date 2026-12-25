import { createKeptStore, type KeptStore } from "../ui-state/keptText.ts";
import type { ForgePort } from "./forgePort.ts";

export type DiscussionSnapshot = {
  readonly pending: boolean;
  readonly uncertain: boolean;
  readonly message: string | null;
  readonly unavailable: ReadonlyArray<string>;
  readonly drafts: Readonly<Record<string, string>>;
};
const EMPTY: DiscussionSnapshot = { pending: false, uncertain: false, message: null, unavailable: [], drafts: {} };
const stores = new WeakMap<ForgePort, KeptStore<DiscussionSnapshot>>();

export function discussionStore(port: ForgePort) {
  let store = stores.get(port);
  if (!store) { store = createKeptStore(); stores.set(port, store); }
  const state = store;
  return {
    get: (key: string): DiscussionSnapshot => state.get(key) ?? EMPTY,
    subscribe: state.subscribe,
    update: (key: string, change: (current: DiscussionSnapshot) => DiscussionSnapshot) => state.update(key, (current) => {
      const next = change(current ?? EMPTY);
      return !next.pending && !next.uncertain && !next.message && !next.unavailable.length && !Object.keys(next.drafts).length ? undefined : next;
    }),
  };
}

export function withoutSubmittedDraft(snapshot: DiscussionSnapshot, key: string, submitted: string | undefined): DiscussionSnapshot {
  if (submitted === undefined || snapshot.drafts[key] !== submitted) return snapshot;
  const drafts = { ...snapshot.drafts }; delete drafts[key];
  return { ...snapshot, drafts };
}
