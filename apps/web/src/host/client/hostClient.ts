import { SessionHostClient } from "@goat2/client/session-host-client";
import type { CacheStorage } from "@goat2/client";
import type { OutboxStorage } from "../outbox.ts";
import type { Transport } from "../transport.ts";
import { browserHostClientPlatform } from "./platform.ts";

export class HostClient extends SessionHostClient {
  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null; storageScope?: string | null; cardsWaitForStatus?: boolean }) {
    super(transport, { ...opts, platform: browserHostClientPlatform });
  }
}
