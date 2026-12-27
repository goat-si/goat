import { createContext, useLayoutEffect, useState, useSyncExternalStore } from "react";
import type { HostClient } from "../host/client.ts";
import { cacheLast } from "../lib/cacheLast.ts";
import { createListCardsProjector } from "./listCards.ts";
import { createLiveWorkCards } from "./liveWorkCards.ts";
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
  const withLiveWork = createLiveWorkCards();
  let shown = withLiveWork(client.getSnapshot().state);
  let selected = shown;
  let folded: ReadonlySet<string> = new Set();
  let pendingKeys: Set<string> | null = new Set();
  const displayed = new WeakMap<Cards, { previous: WeakRef<Cards>; keys: readonly string[] }>();
  let shownAt = -Infinity;
  let timer: ReturnType<typeof setTimeout> | undefined;
  let listener: (() => void) | undefined;
  // The visual inputs of the last committed render; null until the first commit, so the first render takes `shown`.
  let committedInputs: ReadonlyArray<unknown> | null = null;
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
    const cards = withLiveWork(client.getSnapshot().state);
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
  const inputsChanged = (inputs: ReadonlyArray<unknown>) => {
    const committed = committedInputs;
    return committed !== null && (inputs.length !== committed.length || inputs.some((value, index) => !Object.is(value, committed[index])));
  };
  const forProps = () => hidden() ? shown : (latestSelection()?.cards ?? selected);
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
    /** The cards a render with these inputs draws: the latest selection when they differ from the committed ones. */
    snapshotFor: (inputs: ReadonlyArray<unknown>): Cards => inputsChanged(inputs) ? forProps() : shown,
    /** After a commit: remembers its inputs and, when they changed, shows the cards that render drew. */
    commitInputs: (inputs: ReadonlyArray<unknown>) => {
      const changed = inputsChanged(inputs);
      committedInputs = inputs;
      if (changed && !hidden()) flush();
    },
    project: createListCardsProjector(changedKeys),
  };
}

export function useSidebarCards(client: Pick<HostClient, "subscribe" | "getSnapshot">, inputs: ReadonlyArray<unknown>) {
  // The store holds the shown cards, the committed inputs and its timer, so one is kept per client.
  const [storeFor] = useState(() => cacheLast(sidebarCardsStore));
  const store = storeFor(client);
  // The committed inputs and the held cards live in the store, outside React. useSyncExternalStore calls the snapshot
  // function on every render, so a render whose inputs changed reads the latest cards at once without a render-time ref.
  const snapshot = () => store.snapshotFor(inputs);
  const cards = useSyncExternalStore(store.subscribe, snapshot, snapshot);
  useLayoutEffect(() => { store.commitInputs(inputs); });
  return { cards, flush: store.flush, setFolded: store.setFolded, project: store.project };
}
