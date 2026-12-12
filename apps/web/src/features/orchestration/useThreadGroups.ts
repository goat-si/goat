// The host's thread groups (P15-6) for React: one shared subscribe_thread_groups per client however many components
// read it (@goat2/client ThreadGroupsFeedController counts the watchers), none while host_status.threadGroups is off.
import { useSyncExternalStore } from "react";
import type { ThreadGroup } from "@goat2/contracts-rs";
import type { ThreadGroupsFeed } from "@goat2/client";

/** The part of HostClient the feed needs. */
export interface ThreadGroupsSource {
  readonly watchThreadGroups: (cb: (feed: ThreadGroupsFeed) => void) => () => void;
}

type Subscribe = (onChange: () => void) => () => void;

const EMPTY: ThreadGroupsFeed = Object.freeze({ supported: null, live: false, groups: [], refusal: null });
const latest = new WeakMap<object, ThreadGroupsFeed>();
const NO_SUBSCRIPTION: Subscribe = () => () => {};
// One subscribe function per client: a new one on every render would make React drop the last watcher between renders,
// which sends unsubscribe and subscribe_thread_groups again.
const subscribers = new WeakMap<ThreadGroupsSource, Subscribe>();

const usable = (client: Partial<ThreadGroupsSource> | null | undefined): client is ThreadGroupsSource =>
  typeof client?.watchThreadGroups === "function";

function subscriberOf(client: Partial<ThreadGroupsSource> | null | undefined): Subscribe {
  if (!usable(client)) return NO_SUBSCRIPTION;
  let subscribe = subscribers.get(client);
  if (!subscribe) {
    subscribe = (onChange) =>
      client.watchThreadGroups((feed) => {
        latest.set(client, feed);
        onChange();
      });
    subscribers.set(client, subscribe);
  }
  return subscribe;
}

/** The groups now, for code outside React (the row menu); empty before the first snapshot. */
export function currentThreadGroups(client: Partial<ThreadGroupsSource> | null | undefined): ThreadGroupsFeed {
  return (client && latest.get(client)) ?? EMPTY;
}

export function useThreadGroups(client: Partial<ThreadGroupsSource> | null | undefined): ThreadGroupsFeed {
  return useSyncExternalStore(subscriberOf(client), () => currentThreadGroups(client), () => EMPTY);
}

/** The groups when the host keeps them; null on a host without thread groups (or before it says). */
export function useKeptThreadGroups(client: Partial<ThreadGroupsSource> | null | undefined): readonly ThreadGroup[] | null {
  const feed = useThreadGroups(client);
  return feed.supported === true ? feed.groups : null;
}
