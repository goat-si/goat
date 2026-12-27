// HostClient: the shared host client core (@goat2/client hostClient/) on the browser platform (./client/platform.ts).
// React reads it via HostProvider; ./client/cache.ts keeps its cards in localStorage.
import type { CacheStorage } from "@goat2/client";
import { SessionHostClient } from "@goat2/client/session-host-client";
import { browserHostClientPlatform } from "./client/platform.ts";
import type { OutboxStorage } from "./outbox.ts";
import type { Transport } from "./transport.ts";

export class HostClient extends SessionHostClient {
  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null; storageScope?: string | null; cardsWaitForStatus?: boolean }) {
    super(transport, { ...opts, platform: browserHostClientPlatform });
  }
}
