import { useCallback, useEffect, useMemo, useRef, useState } from "react";

/** What the "new messages" pill counts: the bot's messages and the pages it made (html.render). */
export function goatBotNewBelowIds(rows: ReadonlyArray<{ readonly kind: string; readonly id: string }>): string[] {
  return rows.flatMap((row) => (row.kind === "bot" || row.kind === "html-render" ? [row.id] : []));
}

/**
 * Which bot messages arrived below while the person read further up the chat, as the web's bot chat
 * counts them (apps/web/src/bot-home/botChatUnread.ts). A message that arrives while the chat shows
 * its end is read as it comes; one loaded above (older history) never counts; a message that keeps
 * growing (streaming) counts once, when it first shows.
 */
export interface GoatBotNewBelow {
  readonly scope: string;
  readonly known: ReadonlyArray<string>;
  readonly unread: ReadonlyArray<string>;
  readonly atEnd: boolean;
}

export type GoatBotNewBelowAction =
  | { readonly type: "messages"; readonly ids: ReadonlyArray<string> }
  | { readonly type: "scroll"; readonly atEnd: boolean }
  /** The person jumped to the end or sent a message. */
  | { readonly type: "caught-up" };

export function initialGoatBotNewBelow(
  scope: string,
  ids: ReadonlyArray<string>,
): GoatBotNewBelow {
  return { scope, known: ids, unread: [], atEnd: true };
}

export function goatBotNewBelowReducer(
  state: GoatBotNewBelow,
  action: GoatBotNewBelowAction,
): GoatBotNewBelow {
  switch (action.type) {
    case "messages": {
      const known = new Set(state.known);
      let lastKnown = -1;
      action.ids.forEach((id, index) => {
        if (known.has(id)) lastKnown = index;
      });
      const added = action.ids.filter((id) => !known.has(id));
      if (added.length === 0) return state;
      // Only messages after one already shown are new; a page that shares none with what was shown
      // is older history.
      const disjoint = lastKnown < 0 && state.known.length > 0;
      const fresh = disjoint ? [] : action.ids.slice(lastKnown + 1).filter((id) => !known.has(id));
      const next = { ...state, known: [...state.known, ...added] };
      if (state.atEnd || fresh.length === 0) return next;
      return { ...next, unread: [...state.unread, ...fresh] };
    }
    case "scroll":
      if (action.atEnd === state.atEnd) return state;
      return action.atEnd ? { ...state, atEnd: true, unread: [] } : { ...state, atEnd: false };
    case "caught-up":
      return state.unread.length === 0 ? state : { ...state, unread: [] };
  }
}

/**
 * The count for the chat's "new messages" pill that points down: bot messages and pages that
 * arrived since the person scrolled up. `scope` names the conversation; another one starts with
 * nothing new.
 */
export function useGoatBotNewBelow(
  rows: ReadonlyArray<{ readonly kind: string; readonly id: string }>,
  scope: string,
) {
  const ids = useMemo(() => goatBotNewBelowIds(rows), [rows]);
  const [state, setState] = useState(() => initialGoatBotNewBelow(scope, ids));
  const base = state.scope === scope ? state : initialGoatBotNewBelow(scope, ids);
  const current = goatBotNewBelowReducer(base, { type: "messages", ids });
  if (current !== state) setState(current);
  const atEndRef = useRef(current.atEnd);
  // oxlint-disable-next-line goat/react-effect-budget -- mirrors latest atEnd (including scope resets) so 30-60Hz scroll ticks skip redundant setState calls
  useEffect(() => {
    atEndRef.current = current.atEnd;
  }, [current.atEnd]);
  /** The list scrolled: whether it shows its end now. */
  const onScroll = useCallback((atEnd: boolean) => {
    if (atEndRef.current === atEnd) return;
    atEndRef.current = atEnd;
    setState((prev) => goatBotNewBelowReducer(prev, { type: "scroll", atEnd }));
  }, []);
  const caughtUp = useCallback(
    () => setState((prev) => goatBotNewBelowReducer(prev, { type: "caught-up" })),
    [],
  );
  return { count: current.atEnd ? 0 : current.unread.length, onScroll, caughtUp };
}
