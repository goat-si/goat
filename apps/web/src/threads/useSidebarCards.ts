import { createContext, useLayoutEffect, useMemo, useRef, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { createListCardsProjector } from "./listCards.ts";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { ThreadCard } from "../host/wire.ts";
import { quietCardsEqual, sameApartFromStreaming } from "./quietCards.ts";

export const SIDEBAR_CARDS_INTERVAL_MS = 100;
export const SidebarCardsFlushContext = createContext<(() => void) | null>(null);
type Cards = Readonly<Record<string, ThreadCard>>;

/** A private visual subscription. The host and its other subscribers remain live. */
function sidebarCardsStore(client: Pick<HostClient, "subscribe" | "getSnapshot">) {
  let shown = client.getSnapshot().state.cards;
  let selected = shown;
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
      return old === next || (old !== undefined && next !== undefined && sameApartFromStreaming(old, next));
    }) : quietCardsEqual(selected, cards);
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
    forProps: () => hidden() ? shown : (latestSelection()?.cards ?? selected),
    commitProps: () => { if (!hidden()) flush(); },
    project: createListCardsProjector(changedKeys),
  };
}

export function useSidebarCards(client: Pick<HostClient, "subscribe" | "getSnapshot">, inputs: ReadonlyArray<unknown>) {
  const store = useMemo(() => sidebarCardsStore(client), [client]);
  const previous = useRef<{ store: typeof store; inputs: ReadonlyArray<unknown> }>({ store, inputs });
  const changed = previous.current.store !== store || inputs.length !== previous.current.inputs.length || inputs.some((value, index) => !Object.is(value, previous.current.inputs[index]));
  const snapshot = useSyncExternalStore(store.subscribe, store.getSnapshot, store.getSnapshot);
  const cards = changed ? store.forProps() : snapshot;
  useLayoutEffect(() => {
    previous.current = { store, inputs };
    if (changed) store.commitProps();
  });
  return { cards, flush: store.flush, project: store.project };
}
