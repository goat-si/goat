// The host's projects (subscribe_projects, lane C C5-2c; served by lane P5-P's projects module). Until the module lands
// the host refuses the subscription: the feed is empty and says why (unavailable).
import { useSyncExternalStore } from "react";
import type { MachineRef } from "@goat2/contracts-rs";
import { useClient } from "./HostProvider.tsx";
import type { MachineProjectsFeed, ProjectsFeed } from "@goat2/client";

/** The projects feed with whether the host has answered it: until then an empty list says nothing about its projects. */
export interface HostProjectsFeed extends ProjectsFeed {
  readonly loaded: boolean;
}

const EMPTY: HostProjectsFeed = { projects: [], unavailable: null, loaded: false };

interface ProjectsClient {
  watchProjects(cb: (feed: ProjectsFeed) => void): () => void;
  watchProjects(cb: (feed: MachineProjectsFeed) => void, machine: MachineRef): () => void;
  retryProjects?(): void;
}

interface ProjectsStore {
  readonly subscribe: (notify: () => void) => () => void;
  readonly getSnapshot: () => HostProjectsFeed;
  readonly retry: () => void;
}

const DISABLED_STORE: ProjectsStore = {
  subscribe: () => () => {},
  getSnapshot: () => EMPTY,
  retry: () => {},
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
        const onFeed = (feed: ProjectsFeed | MachineProjectsFeed) => {
          snapshot = { projects: feed.projects, unavailable: feed.unavailable, loaded: !("state" in feed) || feed.state !== "pending" };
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
    retry() {
      if (machine || !client.retryProjects) return;
      snapshot = EMPTY;
      for (const listener of [...listeners]) listener();
      client.retryProjects();
    },
  };
  byMachine.set(key, store);
  return store;
}

export function useHostProjects(
  machine?: MachineRef | null,
  options?: { readonly enabled?: boolean },
): HostProjectsFeed {
  const client = useClient();
  const enabled = options?.enabled ?? true;
  const store = enabled ? projectsStore(client, machine) : DISABLED_STORE;
  return useSyncExternalStore(store.subscribe, store.getSnapshot, () => EMPTY);
}

/** Asks this host for its projects again after it refused them; the list is unknown until it answers. */
export function useRetryHostProjects(): () => void {
  const client = useClient();
  return () => projectsStore(client).retry();
}
