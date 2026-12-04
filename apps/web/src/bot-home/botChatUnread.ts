// W3-Chat S2g (Grok Bot hands-on RM-11): which bot answers are new to a person reading older messages. Answers that
// arrive while the chat is scrolled up count; answers loaded above (older history) and answers that arrive while the
// person is at the bottom do not. The divider marks the first answer of the current unread batch.

export interface UnreadState {
  readonly threadId: string | null;
  readonly known: readonly string[];
  readonly unread: readonly string[];
  readonly dividerKey: string | null;
  readonly atBottom: boolean;
}

export type UnreadAction =
  | { readonly type: "reset"; readonly threadId: string | null; readonly keys: readonly string[] }
  /** `baseline`: the log is still replaying (not caught up), so these answers are read history. */
  | { readonly type: "answers"; readonly keys: readonly string[]; readonly baseline?: boolean }
  | { readonly type: "scroll"; readonly atBottom: boolean }
  | { readonly type: "jumped" }
  | { readonly type: "dismissed" }
  | { readonly type: "sent" };

export function initialUnread(threadId: string | null, keys: readonly string[]): UnreadState {
  return { threadId, known: keys, unread: [], dividerKey: null, atBottom: true };
}

export function unreadReducer(state: UnreadState, action: UnreadAction): UnreadState {
  switch (action.type) {
    case "reset":
      return initialUnread(action.threadId, action.keys);
    case "answers": {
      const known = new Set(state.known);
      let lastKnown = -1;
      action.keys.forEach((key, index) => {
        if (known.has(key)) lastKnown = index;
      });
      const added = action.keys.filter((key) => !known.has(key));
      if (added.length === 0) return state;
      // Only answers after one already known are new; a replay before the log caught up, or a history page that
      // shares no answer with what was known, is read history (terra P2, S2g review).
      const disjoint = lastKnown < 0 && state.known.length > 0;
      const fresh = action.baseline || disjoint ? [] : action.keys.slice(lastKnown + 1).filter((key) => !known.has(key));
      const next = { ...state, known: [...state.known, ...added] };
      if (state.atBottom || fresh.length === 0) return next;
      return {
        ...next,
        unread: [...state.unread, ...fresh],
        dividerKey: state.unread.length === 0 ? (fresh[0] ?? null) : state.dividerKey,
      };
    }
    case "scroll":
      if (action.atBottom === state.atBottom) return state;
      return action.atBottom ? { ...state, atBottom: true, unread: [] } : { ...state, atBottom: false };
    case "jumped":
      return state.unread.length === 0 ? state : { ...state, unread: [] };
    case "dismissed":
    case "sent":
      return state.unread.length === 0 && state.dividerKey === null ? state : { ...state, unread: [], dividerKey: null };
  }
}

/** Within this many pixels of the end the chat counts as read to the bottom. */
export const AT_BOTTOM_SLACK_PX = 48;

export function scrolledToBottom(el: { readonly scrollHeight: number; readonly scrollTop: number; readonly clientHeight: number }): boolean {
  return el.scrollHeight - el.scrollTop - el.clientHeight <= AT_BOTTOM_SLACK_PX;
}
