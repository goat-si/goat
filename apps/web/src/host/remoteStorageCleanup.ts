// Per-machine Settings > Storage cleanup feeds and runs live in @goat2/client (Part 3 slice 5C), shared with the
// phone. This module keeps the web import path and gives the shared registry the browser timers.
import {
  RemoteStorageCleanupRegistry as SharedRemoteStorageCleanupRegistry,
  type RemoteStorageTransport,
} from "@goat2/client";

export {
  REMOTE_STORAGE_RETRY_MS,
  remoteStorageOutdatedError,
  type RemoteRunFrame,
  type RemoteStorageCleanupFeed,
  type RemoteStorageCommandResult,
  type RemoteStorageTransport,
} from "@goat2/client";

export class RemoteStorageCleanupRegistry extends SharedRemoteStorageCleanupRegistry<ReturnType<typeof setTimeout>> {
  constructor(transport: RemoteStorageTransport) {
    super(transport, {
      setTimeout: (callback, ms) => setTimeout(callback, ms),
      clearTimeout: (handle) => clearTimeout(handle),
    });
  }
}
