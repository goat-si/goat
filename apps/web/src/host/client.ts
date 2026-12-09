// HostClient: owns the transport, the folded state (store.ts) and the outbox; React reads it via HostProvider.
// Its layer chain is the shared host client core (@goat2/client hostClient/); ./client/ keeps the browser platform
// and the localStorage cache. This file is the public entry point; other shared names come from @goat2/client.
export type {
  AppearanceReadAnswer,
  AppearanceSettingsPatch,
  BrowserOwnerEvent,
  CacheStorage,
  CardChanges,
  FleetFeed,
  HostSnapshot,
  MachineProjectsFeed,
  ProjectsFeed,
  SearchThreadsAnswer,
  StorageCleanupFeed,
  WorkspaceFileScope,
  WorkspaceWatchFrame,
} from "@goat2/client";
export { newId } from "@goat2/client";
export { localStorageCache } from "./client/cache.ts";
export { HostClient } from "./client/hostClient.ts";
