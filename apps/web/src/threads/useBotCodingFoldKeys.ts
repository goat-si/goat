// The "Bots · N running" fold's membership (D5): one set the fold (BotCodingFold.tsx) and the Threads list
// (listCards.ts listCardOf) both read, so a bot's coding thread is never in both on any frame (with bot conversations
// hidden, the list never shows it; with them shown, the list takes it when the fold lets it go).
// A thread joins while its run is active (activeRunId) and stays BOT_CODING_HOLD_MS after the run ends: between two
// turns, or while a launch settles, the run clears for a moment, and without the hold the fold blinked out (and, with bot
// conversations shown, the thread jumped to the list and back). Only a run seen on settled live cards is held: a
// cached or replaying card's run may have ended long ago, and holding it would draw the line for a moment at startup.
//
// An external store per host client (no effects): it listens to the client while React reads it, owns one timer per
// held key, and publishes a new set only when membership changed, so a streaming frame re-renders nothing.
import { useSyncExternalStore } from "react";
import { changedCardKeys } from "../host/cardRevisions.ts";
import type { HostClient } from "../host/client.ts";
import { useClient } from "../host/HostProvider.tsx";
import { cardsSettled } from "../host/store.ts";
import type { ThreadCard } from "../host/wire.ts";
import { cardsSubscribeOf } from "../lib/cardsSubscribe.ts";
import { BOT_CODING_HOLD_MS, runningBotCodingKeys, runsAsBotCoding, sameKeys } from "./botCodingFold.ts";

type Client = Pick<HostClient, "subscribe" | "getSnapshot"> & { readonly subscribeCards?: HostClient["subscribeCards"] };
type FoldKeysStore = { readonly subscribe: (listener: () => void) => () => void; readonly get: () => ReadonlySet<string> };

const NO_KEYS: ReadonlySet<string> = new Set();
const stores = new WeakMap<Client, Map<number, FoldKeysStore>>();

export function botCodingFoldKeysStore(client: Client, holdMs: number): FoldKeysStore {
  let byHold = stores.get(client);
  if (!byHold) { byHold = new Map(); stores.set(client, byHold); }
  const hit = byHold.get(holdMs);
  if (hit) return hit;
  let lastCards: Readonly<Record<string, ThreadCard>> | null = null;
  let running: readonly string[] = [];
  let runningSet = new Set<string>();
  let settled = false;
  const held = new Map<string, ReturnType<typeof setTimeout>>();
  let keys: ReadonlySet<string> = NO_KEYS;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;

  const publish = () => {
    const next = held.size === 0 && running.length === 0 ? NO_KEYS : new Set([...running, ...held.keys()]);
    if (next.size === keys.size && [...next].every((key) => keys.has(key))) return false;
    keys = next;
    return true;
  };
  const notify = () => { for (const listener of listeners) listener(); };
  const sync = (hold: boolean) => {
    const snapshot = client.getSnapshot();
    const cards = snapshot.state.cards;
    const nextSettled = cardsSettled(snapshot.state) && !snapshot.fromCache;
    if (cards === lastCards && nextSettled === settled) return false;
    const changed = lastCards !== null ? changedCardKeys(lastCards, cards) : null;
    lastCards = cards;
    let nextRunning: readonly string[];
    if (changed !== null) {
      let runningChanged = false;
      for (const key of changed) {
        const card = cards[key];
        const runs = card !== undefined && runsAsBotCoding(card);
        if (runs !== runningSet.has(key)) {
          if (runs) runningSet.add(key);
          else runningSet.delete(key);
          runningChanged = true;
        }
      }
      nextRunning = runningChanged ? [...runningSet].sort() : running;
    } else {
      nextRunning = runningBotCodingKeys(cards);
      runningSet = new Set(nextRunning);
    }
    // A held thread that was archived, removed or reclassified leaves at once; only a card still there is held.
    const holdable = (key: string) => {
      const card = cards[key];
      return card !== undefined && card.botWorkKind === "coding" && !card.archivedAt;
    };
    let dropped = false;
    for (const [key, timer] of held) {
      if (holdable(key)) continue;
      clearTimeout(timer);
      held.delete(key);
      dropped = true;
    }
    if (sameKeys(nextRunning, running) && nextSettled === settled) return dropped && publish();
    if (hold && settled) {
      for (const key of running) {
        if (nextRunning.includes(key) || held.has(key) || !holdable(key)) continue;
        held.set(key, setTimeout(() => {
          held.delete(key);
          if (publish()) notify();
        }, holdMs));
      }
    }
    for (const key of nextRunning) {
      const timer = held.get(key);
      if (timer !== undefined) { clearTimeout(timer); held.delete(key); }
    }
    running = nextRunning;
    settled = nextSettled;
    return publish();
  };
  const store: FoldKeysStore = {
    subscribe: (listener) => {
      listeners.add(listener);
      if (stop === null) {
        sync(false);
        stop = cardsSubscribeOf(client)(() => { if (sync(true)) notify(); });
      }
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
        // Start clean next time: a hold nobody reads is forgotten with its timer, and the next reader recomputes.
        for (const timer of held.values()) clearTimeout(timer);
        held.clear();
        lastCards = null;
        running = [];
        runningSet = new Set();
        settled = false;
        keys = NO_KEYS;
      };
    },
    // Read outside a subscription (the first render), the running set without holding.
    get: () => { if (stop === null) sync(false); return keys; },
  };
  byHold.set(holdMs, store);
  return store;
}

export function useBotCodingFoldKeys(holdMs: number = BOT_CODING_HOLD_MS): ReadonlySet<string> {
  const store = botCodingFoldKeysStore(useClient(), holdMs);
  return useSyncExternalStore(store.subscribe, store.get, store.get);
}
