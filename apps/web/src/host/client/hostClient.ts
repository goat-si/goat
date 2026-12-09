// HostClient: the shared host client core (@goat2/client HostClientCore: transport, folded state, outbox and feeds) on
// the browser platform (platform.ts); React reads it via HostProvider.
import { HostClientCore } from "@goat2/client";
import type { OutboxStorage } from "../outbox.ts";
import type { Transport } from "../transport.ts";
import type { CacheStorage } from "./shared.ts";
import { browserHostClientPlatform } from "./platform.ts";

export class HostClient extends HostClientCore {
  constructor(transport: Transport, opts: { outbox: OutboxStorage; cache: CacheStorage | null; demo: string | null }) {
    super(transport, { ...opts, platform: browserHostClientPlatform });
  }
}
