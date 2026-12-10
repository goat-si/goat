// The host's projects (subscribe_projects, lane C C5-2c; served by lane P5-P's projects module). Until the module lands
// the host refuses the subscription: the feed is empty and says why (unavailable).
import { useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient } from "./HostProvider.tsx";
import type { MachineProjectsFeed, ProjectsFeed } from "./client.ts";

const EMPTY: ProjectsFeed = { projects: [], unavailable: null };

interface ProjectsClient {
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void;
  watchProjects(cb: (feed: MachineProjectsFeed) => void, machine: MachineRef): () => void;
}

interface ProjectsStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => ProjectsFeed;
}

const DISABLED_STORE: ProjectsStore = {
  subscribe: () => () => {},
  getSnapshot: () => EMPTY,
};

const stores = new WeakMap<ProjectsClient, Map<string, ProjectsStore>>();

/** One store per (host client, machine): watchProjects replays the last feed, and the snapshot stays until the last reader leaves. */
function projectsStore(client: ProjectsClient, machine?: MachineRef | null): ProjectsStore {
  const key = machine ? machine.nodeId : "local";
  let byMachine = stores.get(client);
  if (!byMachine) {
    byMachine = new Map();
    stores.set(client, byMachine);
  }
  const existing = byMachine.get(key);
  if (existing) return existing;
  let snapshot = EMPTY;
  const listeners = new Set<() => void>();
  let stop: (() => void) | null = null;
  const store: ProjectsStore = {
    subscribe(notify) {
      listeners.add(notify);
      if (stop === null) {
        const onFeed = (feed: ProjectsFeed) => {
          snapshot = feed;
          for (const listener of [...listeners]) listener();
        };
        stop = machine ? client.watchProjects(onFeed, machine) : client.watchProjects(onFeed);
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
  byMachine.set(key, store);
  return store;
}

export function useHostProjects(
  machine?: MachineRef | null,
  options?: { readonly enabled?: boolean },
): ProjectsFeed {
  const client = useClient();
  const enabled = options?.enabled ?? true;
  const store = enabled ? projectsStore(client, machine) : DISABLED_STORE;
  return useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY);
}
