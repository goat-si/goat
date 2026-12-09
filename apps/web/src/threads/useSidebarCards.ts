import { createContext, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from "react";
import { useRenderPhase } from "../lib/renderPhase.ts";
import type { HostClient } from "../host/client.ts";
import { createListCardsProjector } from "./listCards.ts";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";
import { quietCardsEqual, quietForSidebar } from "./quietCards.ts";

export const SIDEBAR_CARDS_INTERVAL_MS = 100;
export const SidebarCardsFlushContext = createContext<(() => void) | null>(null);
/**
 * PERF-P0-05: the list names the store keys of the launched threads it folds out of sight (no row drawn); their
 * routine frames keep the cards the sidebar has. A key that leaves the set (its group opened) takes the live cards at
 * once, so the row it gains draws the current card.
 */
export const SidebarFoldedKeysContext = createContext<((keys: ReadonlySet<string>) => void) | null>(null);
type Cards = Readonly<Record<string, ThreadCard>>;

/** A private visual subscription. The host and its other subscribers remain live. */
function sidebarCardsStore(client: Pick<HostClient, "subscribe" | "getSnapshot">) {
  let shown = client.getSnapshot().state.cards;
  let selected = shown;
  let folded: ReadonlySet<string> = new Set();
  let pendingKeys: Set<string> | null = new Set();
  const displayed = new WeakMap<Cards, { previous: WeakRef<Cards>; keys: readonly string[] }>();
  let shownAt = -Infinity;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let listener: (() => void) | undefined;
  const hidden = () => typeof document !== "undefined" && document.visibilityState === "hidden";
  const cancel = () => { if (timer !== undefined) clearTimeout(timer); timer = undefined; };
  const take = (notify: boolean) => {
    cancel();
    if (shown === selected) return;
    if (pendingKeys !== null) displayed.set(selected, { previous: new WeakRef(shown), keys: [...pendingKeys] });
    else displayed.delete(selected);
    shown = selected;
    pendingKeys = new Set();
    shownAt = performance.now();
    if (notify) listener?.();
  };
  const latestSelection = () => {
    const cards = client.getSnapshot().state.cards;
    if (cards === selected) return null;
    const keys = changedCardKeys(selected, cards);
    const quiet = keys ? keys.every((key) => {
      const old = selected[key];
      const next = cards[key];
      return old === next || (old !== undefined && next !== undefined && quietForSidebar(old, next, folded.has(key)));
    }) : quietCardsEqual(selected, cards, folded);
    return quiet ? null : { cards, keys };
  };
  const refresh = () => {
    const next = latestSelection();
    if (!next) return;
    if (pendingKeys && next.keys) {
      for (const key of next.keys) pendingKeys.add(key);
    } else {
      pendingKeys = null;
    }
    selected = next.cards;
  };
  const flush = () => { refresh(); take(true); };
  const setFolded = (next: ReadonlySet<string>) => {
    if (next.size === folded.size && [...next].every((key) => folded.has(key))) return;
    const released = [...folded].some((key) => !next.has(key));
    folded = next;
    if (released) flush();
  };
  const schedule = () => {
    refresh();
    if (hidden() || timer !== undefined || shown === selected) return;
    const delay = Math.max(0, SIDEBAR_CARDS_INTERVAL_MS - (performance.now() - shownAt));
    if (delay === 0) take(true);
    else timer = setTimeout(flush, delay);
  };
  const visibility = () => {
    if (hidden()) cancel();
    else { shownAt = performance.now(); schedule(); }
  };
  const changedKeys = (previous: Cards, next: Cards): readonly string[] | null => {
    if (previous === shown && next === selected) return pendingKeys === null ? null : [...pendingKeys];
    const revision = displayed.get(next);
    return revision?.previous.deref() === previous ? revision.keys : null;
  };
  return {
    getSnapshot: (): Cards => shown,
    subscribe: (cb: () => void) => {
      listener = cb;
      const unsubscribe = client.subscribe(schedule);
      if (typeof document !== "undefined") document.addEventListener("visibilitychange", visibility);
      schedule();
      return () => { unsubscribe(); if (typeof document !== "undefined") document.removeEventListener("visibilitychange", visibility); cancel(); listener = undefined; };
    },
    flush,
    setFolded,
    forProps: () => hidden() ? shown : (latestSelection()?.cards ?? selected),
    commitProps: () => { if (!hidden()) flush(); },
    project: createListCardsProjector(changedKeys),
  };
}

export function useSidebarCards(client: Pick<HostClient, "subscribe" | "getSnapshot">, inputs: ReadonlyArray<unknown>) {
  const store = useMemo(() => sidebarCardsStore(client), [client]);
  const previous = useRef<{ store: typeof store; inputs: ReadonlyArray<unknown> }>({ store, inputs });
  // The previous inputs and the store's held cards change outside React: compare and read them on every render, as
  // before this hook compiled.
  const changed = useRenderPhase(() => previous.current.store !== store || inputs.length !== previous.current.inputs.length || inputs.some((value, index) => !Object.is(value, previous.current.inputs[index])));
  const snapshot = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const cards = useRenderPhase(() => changed ? store.forProps() : snapshot);
  useLayoutEffect(() => {
    previous.current = { store, inputs };
    if (changed) store.commitProps();
  });
  return { cards, flush: store.flush, setFolded: store.setFolded, project: store.project };
}
