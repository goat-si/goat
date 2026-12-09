import { useSyncExternalStore } from "react";

/**
 * Which conversation's find bar is open and what it looks for. One bar at a time, as on the web
 * (`threadFindStore`). Screens read only whether their bar is open, so typing re-renders the bar
 * alone; the bar reads the query.
 */
export interface ConversationFindState {
  /** The conversation: `scopedThreadKey` for a thread, `bot:<env>:<thread>` for a bot chat. */
  readonly key: string | null;
  readonly query: string;
  /** Bumped on every open, so a second Cmd+F refocuses the field and selects its text. */
  readonly openId: number;
}

let state: ConversationFindState = { key: null, query: "", openId: 0 };
const listeners = new Set<() => void>();

function update(next: ConversationFindState) {
  if (next.key === state.key && next.query === state.query && next.openId === state.openId) return;
  state = next;
  for (const listener of listeners) listener();
}

/** Opens the bar in `key`; reopening the same conversation keeps its words unless `query` replaces them. */
export function openConversationFind(key: string, query?: string): void {
  update({
    key,
    query: query ?? (state.key === key ? state.query : ""),
    openId: state.openId + 1,
  });
}

/** Closes the bar, or only `key`'s when given (a screen closing must not close another's). */
export function closeConversationFind(key?: string): void {
  if (key !== undefined && state.key !== key) return;
  update({ key: null, query: "", openId: state.openId });
}

export function setConversationFindQuery(key: string, query: string): void {
  if (state.key !== key) return;
  update({ ...state, query });
}

export function readConversationFind(): ConversationFindState {
  return state;
}

export function subscribeConversationFind(listener: () => void): () => void {
  listeners.add(listener);
  return () => {
    listeners.delete(listener);
  };
}

/** Whether `key`'s bar is open: a boolean, so a screen re-renders on open and close only. */
export function useConversationFindOpen(key: string | null): boolean {
  return useSyncExternalStore(subscribeConversationFind, () => key !== null && state.key === key);
}

export function useConversationFindQuery(): string {
  return useSyncExternalStore(subscribeConversationFind, () => state.query);
}

export function useConversationFindOpenId(): number {
  return useSyncExternalStore(subscribeConversationFind, () => state.openId);
}
