// Send-first outbox (docs/structure/30_wire.md "UI outbox", owner 2026-11-28; plan 020 Revision 1 + 5).
// Entries are keyed by clientRequestId and persisted before anything is sent. Never resent automatically.
import {
  Outbox as SharedOutbox,
  createStorageOutbox,
  memoryStorage,
  type OutboxEntry,
  type OutboxOptions,
  type OutboxStatus,
  type OutboxStorage,
  type OutboxTarget,
  type StoragePort,
} from "@goat2/client";
import { recordSendTrace } from "./sendTrace.ts";

export {
  memoryStorage,
  type OutboxEntry,
  type OutboxStatus,
  type OutboxStorage,
  type OutboxTarget,
};

/** The browser's localStorage, looked up on each use: reading the global throws where storage is blocked. */
export const browserLocalStorage = (): StoragePort => localStorage;

/** The outbox persisted as JSON in a StoragePort (@goat2/client storage): a missing, blocked or unparsable store loads
 * as empty; a refused write (storage full or blocked) leaves the entries in memory. */
export const localStorageOutbox = (
  key = "goat2.outbox.v1",
  storage: () => StoragePort = browserLocalStorage,
): OutboxStorage => createStorageOutbox(key, storage);

export class Outbox extends SharedOutbox {
  constructor(
    storage: OutboxStorage,
    newId: () => string,
    now: () => string = () => new Date().toISOString(),
    options?: OutboxOptions,
  ) {
    super(storage, newId, now, { onTrace: options?.onTrace ?? recordSendTrace });
  }
}
