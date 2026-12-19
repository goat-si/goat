// Settings > Bots > External HTTP API. A plaintext key exists only in the resolved command value;
// this adapter returns it to the mounted card and never caches or logs it.
import type { BotApiKeyStatus, BotApiOp, BotApiResult } from "@goat2/contracts-rs";
import { redactBotApiSecrets } from "@goat2/client";
import type { HostClient } from "../host/client.ts";
import { webT } from "../i18n/index.ts";

export interface BotApiHostPort {
  run(request: BotApiOp): Promise<BotApiResult>;
}

export class BotApiHostError extends Error {
  readonly reason: string;

  constructor(message: string, reason = "failed") {
    super(redactBotApiSecrets(message));
    this.name = "BotApiHostError";
    this.reason = reason;
  }
}

export function botApiErrorMessage(error: unknown): string {
  return error instanceof Error && error.message
    ? redactBotApiSecrets(error.message)
    : webT("settings.bot.api.commandFailed");
}

export function createBotApiHostPort(client: HostClient): BotApiHostPort {
  return {
    async run(request) {
      try {
        const answer = await client.command({ type: "bot_api", request });
        if (!answer.ok) {
          throw new BotApiHostError(
            answer.error?.message || webT("settings.bot.api.commandFailed"),
            answer.error?.reason ?? answer.error?.code,
          );
        }
        const result = answer.value?.botApi;
        if (!result) throw new BotApiHostError(webT("settings.bot.api.unexpectedReply"), "no_answer");
        return result;
      } catch (error: unknown) {
        if (error instanceof BotApiHostError) throw error;
        throw new BotApiHostError(botApiErrorMessage(error));
      }
    },
  };
}

const ports = new WeakMap<HostClient, BotApiHostPort>();

export function botApiHostPort(client: HostClient): BotApiHostPort {
  let port = ports.get(client);
  if (!port) {
    port = createBotApiHostPort(client);
    ports.set(client, port);
  }
  return port;
}

export interface BotApiStatusSnapshot {
  readonly status: BotApiKeyStatus | null;
  readonly loading: boolean;
  readonly error: string | null;
}

/** Subscription-driven status reads. Only public status enters this store, never a key_issued answer. */
export class BotApiStatusStore {
  private snapshot: BotApiStatusSnapshot = { status: null, loading: true, error: null };
  private readonly listeners = new Set<() => void>();
  private subscribedOnline: boolean | null = null;
  private epoch = 0;
  private readonly subscriptions = {
    online: { subscribe: (listener: () => void) => this.subscribe(true, listener) },
    offline: { subscribe: (listener: () => void) => this.subscribe(false, listener) },
  };

  private readonly port: BotApiHostPort;
  private readonly botId: string;

  constructor(port: BotApiHostPort, botId: string) {
    this.port = port;
    this.botId = botId;
  }

  readonly getSnapshot = (): BotApiStatusSnapshot => this.snapshot;

  subscription(online: boolean): { readonly subscribe: (listener: () => void) => () => void } {
    return online ? this.subscriptions.online : this.subscriptions.offline;
  }

  setStatus(status: BotApiKeyStatus): void {
    this.snapshot = { status, loading: false, error: null };
    for (const listener of this.listeners) listener();
  }

  private subscribe(online: boolean, listener: () => void): () => void {
    this.listeners.add(listener);
    this.sync(online);
    return () => {
      this.listeners.delete(listener);
      if (this.listeners.size === 0) {
        this.subscribedOnline = null;
        this.epoch += 1;
      }
    };
  }

  private sync(online: boolean): void {
    if (this.subscribedOnline === online) return;
    this.subscribedOnline = online;
    const epoch = ++this.epoch;
    if (!online) {
      this.snapshot = { status: null, loading: false, error: null };
      return;
    }
    this.snapshot = { status: null, loading: true, error: null };
    void this.port.run({ op: "status", botId: this.botId }).then((result) => {
      if (epoch !== this.epoch) return;
      if (result.kind !== "status" || result.status.botId !== this.botId) {
        this.snapshot = { status: null, loading: false, error: webT("settings.bot.api.unexpectedReply") };
      } else {
        this.snapshot = { status: result.status, loading: false, error: null };
      }
      for (const listener of this.listeners) listener();
    }, (reason: unknown) => {
      if (epoch !== this.epoch) return;
      this.snapshot = { status: null, loading: false, error: botApiErrorMessage(reason) };
      for (const listener of this.listeners) listener();
    });
  }
}

const statusStores = new WeakMap<BotApiHostPort, Map<string, BotApiStatusStore>>();

export function botApiStatusStore(port: BotApiHostPort, botId: string): BotApiStatusStore {
  let byBot = statusStores.get(port);
  if (!byBot) {
    byBot = new Map();
    statusStores.set(port, byBot);
  }
  let store = byBot.get(botId);
  if (!store) {
    store = new BotApiStatusStore(port, botId);
    byBot.set(botId, store);
  }
  return store;
}
