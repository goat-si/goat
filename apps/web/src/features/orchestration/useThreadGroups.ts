// The host's thread groups (P15-6) for React: one shared subscribe_thread_groups per client however many components
// read it (@goat2/client ThreadGroupsFeedController counts the watchers), none while host_status.threadGroups is off.
import { useCallback, useSyncExternalStore } from "react";
import type { ThreadGroupsFeed } from "@goat2/client";

/** The part of HostClient the feed needs. */
export interface ThreadGroupsSource {
  readonly watchThreadGroups: (cb: (feed: ThreadGroupsFeed) => void) => () => void;
}

const EMPTY: ThreadGroupsFeed = Object.freeze({ supported: null, live: false, groups: [], refusal: null });
const latest = new WeakMap<object, ThreadGroupsFeed>();

const usable = (client: Partial<ThreadGroupsSource> | null | undefined): client is ThreadGroupsSource =>
  typeof client?.watchThreadGroups === "function";

/** The groups now, for code outside React (the row menu); empty before the first snapshot. */
export function currentThreadGroups(client: Partial<ThreadGroupsSource> | null | undefined): ThreadGroupsFeed {
  return (client && latest.get(client)) ?? EMPTY;
}

export function useThreadGroups(client: Partial<ThreadGroupsSource> | null | undefined): ThreadGroupsFeed {
  // One watcher per mounted reader for as long as its client stays: a new subscribe function on every render would
  // drop the last watcher between renders and send unsubscribe and subscribe_thread_groups again.
  const subscribe = useCallback(
    (onChange: () => void) =>
      usable(client)
        ? client.watchThreadGroups((feed) => {
            latest.set(client, feed);
            onChange();
          })
        : () => {},
    [client],
  );
  return useSyncExternalStore(subscribe, () => currentThreadGroups(client), () => EMPTY);
}
