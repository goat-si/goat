import type { GitPreparePullRequestThreadResult } from "@goat2/contracts-rs";
import type { HostClient } from "../../../../host/client.ts";

/** `worktreeUnavailable`: the owning machine refused a worktree checkout as unsupported; Local stays usable. */
export type CheckoutSnapshot = { pending: boolean; uncertain: boolean; unavailable: boolean; worktreeUnavailable: boolean; message: string | null; prepared: GitPreparePullRequestThreadResult | null; mode: "local" | "worktree" | null; startedThreadId: string | null };
const EMPTY: CheckoutSnapshot = { pending: false, uncertain: false, unavailable: false, worktreeUnavailable: false, message: null, prepared: null, mode: null, startedThreadId: null };
type State = { values: Map<string, CheckoutSnapshot>; listeners: Map<string, Set<() => void>> };
const stores = new WeakMap<HostClient, State>();
export function checkoutStore(client: HostClient) {
  let state = stores.get(client); if (!state) { state = { values: new Map(), listeners: new Map() }; stores.set(client, state); }
  const store = state;
  return {
    get: (key: string) => store.values.get(key) ?? EMPTY,
    subscribe: (key: string, listener: () => void) => { const listeners = store.listeners.get(key) ?? new Set(); listeners.add(listener); store.listeners.set(key, listeners); return () => { listeners.delete(listener); if (!listeners.size) store.listeners.delete(key); }; },
    update: (key: string, change: (value: CheckoutSnapshot) => CheckoutSnapshot) => { store.values.set(key, change(store.values.get(key) ?? EMPTY)); for (const listener of store.listeners.get(key) ?? []) listener(); },
  };
}
