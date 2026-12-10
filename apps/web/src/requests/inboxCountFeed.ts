// The host's person inbox (SubscribeInbox) as the needs-you total reads it (needsYouCount.ts, N-0): one reader per
// client, shared by the rail bell, the dock badge and the tray, subscribed to client.watchInbox only while one of them
// listens (the client keeps one wire subscription for all its watchers, InboxBridge's included).
import { useSyncExternalStore } from "react";
import type { InboxFeed } from "@goat2/client";
import type { ThreadCard } from "../host/wire.ts";
import { useClient, useHostSelector } from "../host/HostProvider.tsx";
import { needsYouCount } from "./needsYouCount.ts";

export interface InboxCountReader {
  readonly get: () => InboxFeed | null;
  readonly subscribe: (listener: () => void) => () => void;
}

type InboxClient = { readonly watchInbox?: (cb: (feed: InboxFeed) => void) => () => void };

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

/** The one inbox reader of this client. A client without the inbox feed (a test double) reads null. */
export function inboxCountReaderFor(client: object): InboxCountReader {
  const watchInbox = (client as InboxClient).watchInbox;
  if (typeof watchInbox !== "function") return NO_READER;
  let reader = readers.get(client);
  if (!reader) {
    reader = createReader(watchInbox.bind(client));
    readers.set(client, reader);
  }
  return reader;
}

const allCards = (cards: Readonly<Record<string, ThreadCard>>) => Object.values(cards);

/** The rail bell's total. `enabled` false reads 0 without a pass over the cards (a parent passes the count down). */
export function useNeedsYouCount(enabled = true): number {
  const client = useClient();
  const reader = enabled ? inboxCountReaderFor(client) : NO_READER;
  const feed = useSyncExternalStore(reader.subscribe, reader.get, reader.get);
  return useHostSelector((s) => (enabled ? needsYouCount(allCards(s.state.cards), feed) : 0), Object.is);
}
