import { JwksKeyCache, type AuthRuntime } from "../auth.ts";
import { base64UrlEncode, hexEncode, hmacSha256, utf8Encode } from "../crypto.ts";
import { HostHub } from "../hostHub.ts";
import type {
  BridgeHostFrame,
  BridgeWebSocket,
  BridgeWebSocketEvent,
  BridgeWebSocketPair,
  DurableObjectId,
  DurableObjectNamespace,
  DurableObjectState,
  DurableObjectStorage,
  DurableObjectStub,
  Ed25519PublicJwk,
  Env,
  FetchLike,
  PenEntitlementClaims,
} from "../types.ts";
import { MemoryD1Database } from "./memoryD1.ts";

export { MemoryD1Database };

// Signature checks finish on another thread, so a count of event-loop turns says nothing about how long they take.
export async function waitForCondition(
  predicate: () => boolean,
  timeoutMs = 3_000,
): Promise<void> {
  const globalTimers = globalThis as { readonly setImmediate?: (cb: () => void) => unknown };
  const deadline = Date.now() + timeoutMs;
  while (!predicate() && Date.now() < deadline) {
    await new Promise<void>((resolve) => {
      if (typeof globalTimers.setImmediate === "function") {
        globalTimers.setImmediate(resolve);
      } else {
        queueMicrotask(resolve);
      }
    });
  }
}

export class MockWebSocket implements BridgeWebSocket {
  readyState = 1;
  readonly receivedFrames: BridgeHostFrame[] = [];
  closeCode: number | null = null;
  closeReason: string | null = null;
  peer: MockWebSocket | null = null;
  throwOnSend = false;
  private readonly listeners = new Map<string, ((ev: BridgeWebSocketEvent) => void)[]>();

  accept(): void {
    this.readyState = 1;
  }

  send(message: string): void {
    if (this.throwOnSend) {
      throw new Error("Simulated WebSocket send failure");
    }
    if (this.readyState !== 1) {
      throw new Error("Socket is closed");
    }
    if (this.peer !== null) {
      try {
        this.peer.receivedFrames.push(JSON.parse(message) as BridgeHostFrame);
      } catch {
        // ignore non-JSON
      }
      const handlers = this.peer.listeners.get("message") ?? [];
      for (const h of handlers) {
        h({ data: message });
      }
    }
  }

  close(code = 1000, reason = ""): void {
    if (this.readyState === 3) {
      return;
    }
    this.readyState = 3;
    this.closeCode = code;
    this.closeReason = reason;
    if (this.peer !== null && this.peer.readyState !== 3) {
      this.peer.readyState = 3;
      this.peer.closeCode = code;
      this.peer.closeReason = reason;
      const handlers = this.peer.listeners.get("close") ?? [];
      for (const h of handlers) {
        h({ code, reason });
      }
    }
  }

  addEventListener(
    type: "message" | "close" | "error",
    listener: (event: BridgeWebSocketEvent) => void,
  ): void {
    const arr = this.listeners.get(type) ?? [];
    arr.push(listener);
    this.listeners.set(type, arr);
  }
}

function createMockWebSocketPair(): { client: MockWebSocket; server: MockWebSocket } {
  const client = new MockWebSocket();
  const server = new MockWebSocket();
  client.peer = server;
  server.peer = client;
  return { client, server };
}

class MemoryDurableObjectStorage implements DurableObjectStorage {
  private readonly store = new Map<string, unknown>();
  alarmTime: number | null = null;

  async get<T = unknown>(key: string): Promise<T | undefined> {
    return this.store.get(key) as T | undefined;
  }

  async put<T = unknown>(key: string, value: T): Promise<void> {
    this.store.set(key, value);
  }

  async delete(key: string): Promise<boolean> {
    return this.store.delete(key);
  }

  async setAlarm(scheduledTime: number | Date): Promise<void> {
    this.alarmTime = typeof scheduledTime === "number" ? scheduledTime : scheduledTime.getTime();
  }

  async deleteAlarm(): Promise<void> {
    this.alarmTime = null;
  }
}

export class MockHostHubNamespace implements DurableObjectNamespace {
  readonly hubs = new Map<string, HostHub>();
  readonly clientSockets = new Map<string, MockWebSocket[]>();
  readonly failingTerminateNodes = new Set<string>();
  readonly deliverStatuses: number[] = [];
  private envRef: Env | null = null;
  private runtimeRef: AuthRuntime | null = null;

  attach(env: Env, runtime: AuthRuntime): void {
    this.envRef = env;
    this.runtimeRef = runtime;
  }

  idFromName(name: string): DurableObjectId {
    return { toString: () => name };
  }

  get(id: DurableObjectId): DurableObjectStub {
    const nodeId = id.toString();
    let hub = this.hubs.get(nodeId);
    if (hub === undefined) {
      if (this.envRef === null || this.runtimeRef === null) {
        throw new Error("MockHostHubNamespace not attached");
      }
      const state: DurableObjectState = {
        id,
        storage: new MemoryDurableObjectStorage(),
      };
      hub = new HostHub(state, this.envRef, {
        runtime: this.runtimeRef,
        createWebSocketPair: (): BridgeWebSocketPair => {
          const pair = createMockWebSocketPair();
          const list = this.clientSockets.get(nodeId) ?? [];
          list.push(pair.client);
          this.clientSockets.set(nodeId, list);
          return pair;
        },
        createUpgradeResponse: () => new Response(JSON.stringify({ upgraded: true }), { status: 200 }),
      });
      this.hubs.set(nodeId, hub);
    }
    const targetHub = hub;
    return {
      fetch: async (input: string | URL | Request, init?: RequestInit): Promise<Response> => {
        const req = input instanceof Request ? input : new Request(input.toString(), init);
        const url = new URL(req.url);
        if (url.pathname === "/terminate" && this.failingTerminateNodes.has(nodeId)) {
          return new Response(JSON.stringify({ error: "transient_do_error" }), { status: 503 });
        }
        const resp = await targetHub.fetch(req);
        if (url.pathname === "/deliver") {
          this.deliverStatuses.push(resp.status);
        }
        return resp;
      },
    };
  }
}

export interface Ed25519KeyFixture {
  readonly kid: string;
  readonly privateKey: CryptoKey;
  readonly publicKey: CryptoKey;
  readonly jwk: Ed25519PublicJwk;
  readonly publicKeyHex: string;
}

export async function generateEd25519KeyFixture(kid: string): Promise<Ed25519KeyFixture> {
  const pair = (await crypto.subtle.generateKey("Ed25519", true, [
    "sign",
    "verify",
  ])) as CryptoKeyPair;
  const rawJwk = await crypto.subtle.exportKey("jwk", pair.publicKey);
  const rawPub = new Uint8Array(await crypto.subtle.exportKey("raw", pair.publicKey));
  const jwk: Ed25519PublicJwk = {
    kty: "OKP",
    crv: "Ed25519",
    kid,
    x: rawJwk.x ?? "",
    use: "sig",
    alg: "EdDSA",
  };
  return {
    kid,
    privateKey: pair.privateKey,
    publicKey: pair.publicKey,
    jwk,
    publicKeyHex: hexEncode(rawPub),
  };
}

export async function signEntitlementJws(
  key: Ed25519KeyFixture,
  claims: PenEntitlementClaims,
  headerOverride?: Record<string, unknown>,
): Promise<string> {
  const header = headerOverride ?? { alg: "EdDSA", typ: "JWT", kid: key.kid };
  const hdrB64 = base64UrlEncode(utf8Encode(JSON.stringify(header)));
  const payB64 = base64UrlEncode(utf8Encode(JSON.stringify(claims)));
  const signingInput = `${hdrB64}.${payB64}`;
  const sig = new Uint8Array(
    await crypto.subtle.sign("Ed25519", key.privateKey, utf8Encode(signingInput).buffer as ArrayBuffer),
  );
  return `${signingInput}.${base64UrlEncode(sig)}`;
}

export async function signSlackRequest(
  signingSecret: string,
  timestampSec: number,
  rawBody: string,
): Promise<{ readonly timestamp: string; readonly signature: string }> {
  const ts = String(timestampSec);
  const mac = await hmacSha256(signingSecret, `v0:${ts}:${rawBody}`);
  return { timestamp: ts, signature: `v0=${hexEncode(mac)}` };
}

export async function signDiscordInteraction(
  key: Ed25519KeyFixture,
  timestampSec: number,
  rawBody: string,
): Promise<{ readonly timestamp: string; readonly signature: string }> {
  const ts = String(timestampSec);
  const sig = new Uint8Array(
    await crypto.subtle.sign("Ed25519", key.privateKey, utf8Encode(`${ts}${rawBody}`).buffer as ArrayBuffer),
  );
  return { timestamp: ts, signature: hexEncode(sig) };
}

export interface BridgeTestContext {
  readonly db: MemoryD1Database;
  readonly hubs: MockHostHubNamespace;
  readonly env: Env;
  readonly runtime: AuthRuntime;
  readonly primaryKey: Ed25519KeyFixture;
  readonly secondaryKey: Ed25519KeyFixture;
  readonly discordKey: Ed25519KeyFixture;
  nowSec: number;
  setFetchMock(fn: FetchLike): void;
  mintHostToken(overrides?: Partial<PenEntitlementClaims>, key?: Ed25519KeyFixture): Promise<string>;
}

export async function createBridgeTestContext(
  envOverrides?: Partial<Env>,
): Promise<BridgeTestContext> {
  const db = new MemoryD1Database();
  const hubs = new MockHostHubNamespace();
  const primaryKey = await generateEd25519KeyFixture("key-2026-a");
  const secondaryKey = await generateEd25519KeyFixture("key-2026-b");
  const discordKey = await generateEd25519KeyFixture("discord-app-key");

  let currentNowSec = 1_760_000_000;
  let customFetch: FetchLike | null = null;

  const fetchRouter: FetchLike = async (input, init) => {
    const urlStr = typeof input === "string" ? input : input instanceof URL ? input.toString() : input.url;
    if (customFetch !== null) {
      const resp = await customFetch(input, init);
      if (resp.status !== 418) {
        return resp;
      }
    }
    if (urlStr === "https://auth.trygoat.ai/.well-known/jwks.json") {
      return new Response(JSON.stringify({ keys: [primaryKey.jwk] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    if (urlStr.startsWith("https://auth.trygoat.ai/v1/revocations/feed")) {
      const feedUrl = new URL(urlStr);
      const afterId = Number.parseInt(feedUrl.searchParams.get("afterEventId") ?? "0", 10) || 0;
      return new Response(JSON.stringify({ epoch: "ep-1", latestEventId: afterId, events: [] }), {
        status: 200,
        headers: { "content-type": "application/json" },
      });
    }
    return new Response(JSON.stringify({ error: "unmocked_url", url: urlStr }), { status: 404 });
  };

  const env: Env = {
    DB: db,
    HOST_HUB: hubs,
    BRIDGE_PUBLIC_ORIGIN: "https://channels.trygoat.ai",
    ENTITLEMENT_ISSUER: "https://auth.trygoat.ai",
    ENTITLEMENT_JWKS_URL: "https://auth.trygoat.ai/.well-known/jwks.json",
    ENTITLEMENT_AUDIENCE: "goat2-pen-relay",
    MAX_REVOCATION_STALENESS_SECS: "300",
    REVOCATION_PUSH_SECRET: "push-secret-test-1234567890",
    REVOCATION_FEED_URL: "https://auth.trygoat.ai/v1/revocations/feed",
    REVOCATION_FEED_TOKEN: "feed-token-test-1234567890",
    BRIDGE_STATE_SECRET: "bridge-state-secret-test-9876543210",
    SLACK_CLIENT_ID: "slack-client-id-123",
    SLACK_CLIENT_SECRET: "slack-client-secret-xyz",
    SLACK_SIGNING_SECRET: "slack-signing-secret-abc",
    DISCORD_CLIENT_ID: "discord-client-id-123",
    DISCORD_CLIENT_SECRET: "discord-client-secret-xyz",
    DISCORD_PUBLIC_KEY: discordKey.publicKeyHex,
    DISCORD_BOT_TOKEN: "DISCORD_MANAGED_BOT_TOKEN_SUPER_SECRET",
    TELEGRAM_BOT_USERNAME: "Goat2Bot",
    TELEGRAM_BOT_TOKEN: "123456789:TELEGRAM_MANAGED_BOT_TOKEN_SUPER_SECRET",
    TELEGRAM_WEBHOOK_SECRET: "telegram-webhook-secret-token-xyz",
    ...envOverrides,
  };

  const runtime: AuthRuntime = {
    nowSec: () => currentNowSec,
    fetch: fetchRouter,
    jwksCache: new JwksKeyCache(1_000),
  };

  hubs.attach(env, runtime);
  db.syncMeta = {
    id: 1,
    epoch: "ep-1",
    last_event_id: 0,
    last_synced_at: currentNowSec,
    updated_at: currentNowSec,
  };

  return {
    db,
    hubs,
    env,
    runtime,
    primaryKey,
    secondaryKey,
    discordKey,
    get nowSec() {
      return currentNowSec;
    },
    set nowSec(v: number) {
      currentNowSec = v;
    },
    setFetchMock(fn: FetchLike) {
      customFetch = fn;
    },
    async mintHostToken(overrides?: Partial<PenEntitlementClaims>, key?: Ed25519KeyFixture) {
      const claims: PenEntitlementClaims = {
        accountId: "acct_alpha",
        sub: "acct_alpha",
        nodeId: "node_alpha_1",
        jti: `jti_${Math.random().toString(36).slice(2, 10)}`,
        iss: "https://auth.trygoat.ai",
        aud: "goat2-pen-relay",
        tier: "pro",
        relayAllowed: true,
        scopes: ["uplink"],
        iat: currentNowSec - 10,
        nbf: currentNowSec - 10,
        exp: currentNowSec + 3600,
        ...overrides,
      };
      return signEntitlementJws(key ?? primaryKey, claims);
    },
  };
}
