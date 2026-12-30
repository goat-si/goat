// Share one inbox reader per client while the bell, badge or tray listens.
// Skip the demo host because its permanently empty inbox would erase local counts.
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

/** Cache totals by card map and inbox because the bell checks every host update, including streamed text. */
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
