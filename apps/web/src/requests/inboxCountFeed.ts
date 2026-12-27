// The host's person inbox (SubscribeInbox) as the needs-you total reads it (needsYouCount.ts, N-0): one reader per
// client, shared by the rail bell, the dock badge and the tray, subscribed to client.watchInbox only while one of them
// listens (the client keeps one wire subscription for all its watchers, InboxBridge's included).
// A demo client reads no inbox, as InboxBridge does: the demo host answers SubscribeInbox with an empty list it never
// fills (fake-host/dispatch.ts), so trusting it would zero every local card's count while its threads wait.
import { useSyncExternalStore } from "react";
import type { InboxFeed } from "@goat2/client";
import type { ThreadCard } from "../host/wire.ts";
import { useCardsSelector, useClient } from "../host/HostProvider.tsx";
import { needsYouCount } from "./needsYouCount.ts";

export interface InboxCountReader {
  readonly get: () => InboxFeed | null;
  readonly subscribe: (listener: () => void) => () => void;
}

type InboxClient = {
  readonly watchInbox?: (cb: (feed: InboxFeed) => void) => () => void;
  readonly getSnapshot?: () => { readonly demo?: string | null };
};

const NO_READER: InboxCountReader = { get: () => null, subscribe: () => () => undefined };
const readers = new WeakMap<object, InboxCountReader>();

function createReader(watchInbox: (cb: (feed: InboxFeed) => void) => () => void): InboxCountReader {
  const listeners = new Set<() => void>();
  let last: InboxFeed | null = null;
  let stop: (() => void) | null = null;
  return {
    get: () => last,
    subscribe: (listener) => {
      listeners.add(listener);
      stop ??= watchInbox((feed) => {
        last = feed;
        for (const l of [...listeners]) l();
      });
      return () => {
        listeners.delete(listener);
        if (listeners.size > 0 || stop === null) return;
        const end = stop;
        stop = null;
        last = null;
        end();
      };
    },
  };
}

/** The one inbox reader of this client. A client without the inbox feed (a test double) or a demo client reads null. */
export function inboxCountReaderFor(client: object): InboxCountReader {
  const { watchInbox, getSnapshot } = client as InboxClient;
  if (typeof watchInbox !== "function") return NO_READER;
  // demo is fixed when the client is built (HostClientOptions.demo), so the answer never changes for one client.
  if (typeof getSnapshot === "function" && (getSnapshot.call(client).demo ?? null) !== null) return NO_READER;
  let reader = readers.get(client);
  if (!reader) {
    reader = createReader(watchInbox.bind(client));
    readers.set(client, reader);
  }
  return reader;
}

const totals = new WeakMap<object, { readonly feed: InboxFeed | null; readonly total: number }>();

/**
 * needsYouCount over every card, once per card map and inbox: the bell asks on every host change, streamed text included,
 * and the client publishes a new map whenever a card changes.
 */
export function needsYouTotal(cards: Readonly<Record<string, ThreadCard>>, feed: InboxFeed | null): number {
  const known = totals.get(cards);
  if (known?.feed === feed) return known.total;
  const total = needsYouCount(Object.values(cards), feed);
  totals.set(cards, { feed, total });
  return total;
}

/** The rail bell's total. `enabled` false reads 0 without a pass over the cards (a parent passes the count down). */
export function useNeedsYouCount(enabled = true): number {
  const client = useClient();
  const reader = enabled ? inboxCountReaderFor(client) : NO_READER;
  const feed = useSyncExternalStore(reader.subscribe, reader.get, reader.get);
  return useCardsSelector((s) => (enabled ? needsYouTotal(s.state.cards, feed) : 0), Object.is);
}
