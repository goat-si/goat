// The host's projects (subscribe_projects, lane C C5-2c; served by lane P5-P's projects module). Until the module lands
// the host refuses the subscription: the feed is empty and says why (unavailable).
import { useSyncExternalStore } from "react";
import { useClient } from "./HostProvider.tsx";
import type { ProjectsFeed } from "./client.ts";

const EMPTY: ProjectsFeed = { projects: [], unavailable: null };

interface ProjectsClient {
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void;
}

interface ProjectsStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => ProjectsFeed;
}

const stores = new WeakMap<ProjectsClient, ProjectsStore>();

/** One store per host client: watchProjects replays the last feed, and the snapshot stays until the last reader leaves. */
function projectsStore(client: ProjectsClient): ProjectsStore {
  const existing = stores.get(client);
  if (existing) return existing;
  let snapshot = EMPTY;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: ProjectsStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stop === null) {
        stop = client.watchProjects((feed) => {
          snapshot = feed;
          for (const listener of [...listeners]) listener();
        });
      }
      return () => {
        listeners.delete(notify);
        if (listeners.size > 0 || stop === null) return;
        stop();
        stop = null;
        snapshot = EMPTY;
      };
    },
    getSnapshot() {
      return snapshot;
    },
  };
  stores.set(client, store);
  return store;
}

export function useHostProjects(): ProjectsFeed {
  const client = useClient();
  const store = projectsStore(client);
  return useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY);
}
