import { useContext, useEffect, useLayoutEffect, useRef, useState } from "react";
import { useRenderPhase } from "../../../../lib/renderPhase.ts";
import { SIDEBAR_CARDS_INTERVAL_MS, SidebarCardsFlushContext } from "../../../../threads/useSidebarCards.ts";
import { useLocalNodeId } from "../../state/fleetSnapshot.ts";
import type { ThreadSidebarListProps } from "./ThreadSidebarList.tsx";

/** At most one card update of the list per this many ms while the window is visible (any other prop goes through at once). */
export const VISIBLE_CARDS_INTERVAL_MS = SIDEBAR_CARDS_INTERVAL_MS;

/** The props the list draws (PRD perf.md #14, mesh-30): a hidden window keeps the list as it was and draws it again, once,
 * when it shows (nothing resubscribes or clears); a visible window takes a change of any prop but cards at once, and
 * new cards at most every VISIBLE_CARDS_INTERVAL_MS, the latest winning. Callbacks are passed as stable wrappers that
 * call the caller's latest one, so a caller that makes new functions on every render (ThreadMode) neither counts as a
 * change nor makes the list draw again. */
export function useListProps(props: ThreadSidebarListProps): ShownProps {
  const externalCardsFlush = useContext(SidebarCardsFlushContext);
  const localNodeId = useLocalNodeId();
  const [hidden, setHidden] = useState(() => typeof document !== "undefined" && document.visibilityState === "hidden");
  // When the visible list last took new cards (declared before the visibility effect that writes it).
  const shownAt = useRef(0);
  useEffect(() => {
    // When the window shows again the rest of the app draws first; the list takes its new cards in a task of its own
    // (the interval timer), so the return is two shorter tasks instead of one long one (mesh-30 return phase).
    const update = () => {
      const nowHidden = document.visibilityState === "hidden";
      if (!nowHidden) shownAt.current = performance.now();
      setHidden(nowHidden);
    };
    document.addEventListener("visibilitychange", update);
    return () => document.removeEventListener("visibilitychange", update);
  }, []);
  const latest = useRef(props);
  useLayoutEffect(() => {
    latest.current = props;
  });
  const wrappers = useRef(new Map<string, (...args: never[]) => unknown>());
  const held = useRef<ThreadSidebarListProps | null>(null);
  // Set by the timer: the interval is up, take the pending cards (whatever the clock says; a frozen test clock included).
  const flush = useRef(false);
  const [, wake] = useState(0);
  // The wrappers, the held props and the flush flag are read and written during render on purpose (they decide which
  // props this render draws); useRenderPhase keeps that per render, as before this hook compiled.
  const { shown, due } = useRenderPhase(() => {
    const stable = {} as Record<string, unknown>;
    for (const [key, value] of Object.entries(props)) {
      if (typeof value !== "function") {
        stable[key] = value;
        continue;
      }
      let wrapper = wrappers.current.get(key);
      if (wrapper === undefined) {
        wrapper = (...args: never[]) => (latest.current[key as keyof ThreadSidebarListProps] as (...a: never[]) => unknown)(...args);
        wrappers.current.set(key, wrapper);
      }
      stable[key] = wrapper;
    }
    const next = stable as unknown as ThreadSidebarListProps;
    if (held.current === null) held.current = next;
    const current = held.current;
    let due = false;
    // A hidden window still takes them when the person's read action asks (flush): the read must settle against its card.
    if (!hidden || flush.current) {
      const keys = new Set([...Object.keys(next), ...Object.keys(current)]) as Set<keyof ThreadSidebarListProps>;
      const changed = [...keys].filter((k) => !Object.is(next[k], current[k]));
      if (changed.length === 0) flush.current = false;
      if (changed.length > 0) {
        const now = performance.now();
        // A change of any other prop (the open thread, the fold, providers) is the person's or the host's and is drawn at
        // once, with the latest cards: the list never shows a new selection over cards older than the props beside it.
        const cardsOnly = changed.length === 1 && changed[0] === "cards";
        if (!cardsOnly || externalCardsFlush || flush.current || now - shownAt.current >= VISIBLE_CARDS_INTERVAL_MS) {
          if (changed.includes("cards")) shownAt.current = now;
          held.current = next;
          flush.current = false;
        } else due = true;
      }
    }
    return { shown: held.current, due };
  });
  // New cards that had to wait are drawn when the interval is up (a re-render that takes the latest props).
  useEffect(() => {
    if (!due) return;
    const timer = setTimeout(() => {
      flush.current = true;
      wake((n) => n + 1);
    }, Math.min(VISIBLE_CARDS_INTERVAL_MS, Math.max(0, VISIBLE_CARDS_INTERVAL_MS - (performance.now() - shownAt.current))));
    return () => clearTimeout(timer);
  });
  // The person's own read actions (Clear read, Mark all read) take pending cards at once: their read marks change the
  // cards, and v1's Priority holds decide on the card the list has when the action settles.
  // React Compiler keys this on externalCardsFlush, the dependency the useCallback it replaces listed.
  const takePendingCards = () => {
    externalCardsFlush?.();
    flush.current = true;
    wake((n) => n + 1);
  };
  return { ...shown, takePendingCards, localNodeId };
}

/** The list's props plus how it asks for pending cards now, and this machine's node id (useLocalNodeId): a launch fold
 * never takes another machine's launcher for a same-id thread here (cardShell). */
export type ShownProps = ThreadSidebarListProps & { readonly takePendingCards: () => void; readonly localNodeId: string | null };
