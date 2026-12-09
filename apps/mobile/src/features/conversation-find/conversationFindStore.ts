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
  /**
   * The message a history hit opened the bar on: the bar starts there and leaves the move to the caller's jump
   * (which may still be loading older history), instead of revealing the newest match over it. Typing clears it.
   */
  readonly start: string | null;
}

let state: ConversationFindState = { key: null, query: "", openId: 0, start: null };
const listeners = new Set<() => void>();

function update(next: ConversationFindState) {
  if (
    next.key === state.key &&
    next.query === state.query &&
    next.openId === state.openId &&
    next.start === state.start
  )
    return;
  state = next;
  for (const listener of listeners) listener();
}

/**
 * Opens the bar in `key`; reopening the same conversation keeps its words unless `query` replaces them.
 * `start` is the entry a history hit names (see `start` above).
 */
export function openConversationFind(key: string, query?: string, start?: string): void {
  update({
    key,
    query: query ?? (state.key === key ? state.query : ""),
    openId: state.openId + 1,
    start: start ?? null,
  });
}

/** Closes the bar, or only `key`'s when given (a screen closing must not close another's). */
export function closeConversationFind(key?: string): void {
  if (key !== undefined && state.key !== key) return;
  update({ key: null, query: "", openId: state.openId, start: null });
}

export function setConversationFindQuery(key: string, query: string): void {
  if (state.key !== key) return;
  update({ ...state, query, start: query === state.query ? state.start : null });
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

export function useConversationFindStart(): string | null {
  return useSyncExternalStore(subscribeConversationFind, () => state.start);
}
