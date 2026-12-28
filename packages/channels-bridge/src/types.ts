export const WS_CLOSE_REVOKED = 4401;
export const WS_CLOSE_STALE_REVOCATION = 4503;
export const MAX_WEBHOOK_BODY_BYTES = 512 * 1024;
export const MAX_REVOCATION_BODY_BYTES = 8 * 1024;
export const DEFAULT_REVOCATION_STALENESS_SECS = 300;
export const DEFAULT_ENTITLEMENT_ISSUER = "https://auth.trygoat.ai";
export const DEFAULT_ENTITLEMENT_JWKS_URL = "https://auth.trygoat.ai/.well-known/jwks.json";
export const DEFAULT_ENTITLEMENT_AUDIENCE = "goat2-pen-relay";
export const DEFAULT_BRIDGE_PUBLIC_ORIGIN = "https://channels.trygoat.ai";

export type Platform = "slack" | "discord" | "telegram";

export interface D1Meta {
  readonly changes?: number;
  readonly last_row_id?: number;
}

export interface D1Result<T = Record<string, unknown>> {
  readonly results: readonly T[];
  readonly success: boolean;
  readonly meta: D1Meta;
}

export interface D1PreparedStatement {
  bind(...values: readonly unknown[]): D1PreparedStatement;
  first<T = Record<string, unknown>>(colName?: string): Promise<T | null>;
  run(): Promise<D1Result<Record<string, unknown>>>;
  all<T = Record<string, unknown>>(): Promise<D1Result<T>>;
}

export interface D1Database {
  prepare(query: string): D1PreparedStatement;
  batch<T = Record<string, unknown>>(
    statements: readonly D1PreparedStatement[],
  ): Promise<readonly D1Result<T>[]>;
}

export interface DurableObjectId {
  toString(): string;
}

export interface DurableObjectStub {
  fetch(input: string | URL | Request, init?: RequestInit): Promise<Response>;
}

export interface DurableObjectNamespace {
  idFromName(name: string): DurableObjectId;
  get(id: DurableObjectId): DurableObjectStub;
}

export interface DurableObjectStorage {
  get<T = unknown>(key: string): Promise<T | undefined>;
  put<T = unknown>(key: string, value: T): Promise<void>;
  delete(key: string): Promise<boolean>;
  setAlarm(scheduledTime: number | Date): Promise<void>;
  deleteAlarm(): Promise<void>;
}

export interface DurableObjectState {
  readonly id: DurableObjectId;
  readonly storage: DurableObjectStorage;
  acceptWebSocket?(ws: BridgeWebSocket, tags?: readonly string[]): void;
  getWebSockets?(tag?: string): readonly BridgeWebSocket[];
}

export interface BridgeWebSocket {
  readonly readyState: number;
  accept?(): void;
  send(message: string): void;
  close(code?: number, reason?: string): void;
  addEventListener?(
    type: "message" | "close" | "error",
    listener: (event: BridgeWebSocketEvent) => void,
  ): void;
}

export interface BridgeWebSocketEvent {
  readonly data?: unknown;
  readonly code?: number;
  readonly reason?: string;
}

export interface BridgeWebSocketPair {
  readonly client: BridgeWebSocket;
  readonly server: BridgeWebSocket;
}

export type FetchLike = (
  input: string | URL | Request,
  init?: RequestInit,
) => Promise<Response>;

export interface Ed25519PublicJwk {
  readonly kty: "OKP";
  readonly crv: "Ed25519";
  readonly kid: string;
  readonly x: string;
  readonly use?: string;
  readonly alg?: string;
}

export interface Env {
  readonly DB: D1Database;
  readonly HOST_HUB: DurableObjectNamespace;
  readonly BRIDGE_PUBLIC_ORIGIN?: string;
  readonly ENTITLEMENT_ISSUER?: string;
  readonly ENTITLEMENT_JWKS_URL?: string;
  readonly ENTITLEMENT_AUDIENCE?: string;
  readonly MAX_REVOCATION_STALENESS_SECS?: string;
  readonly REVOCATION_PUSH_SECRET?: string;
  readonly REVOCATION_FEED_URL?: string;
  readonly REVOCATION_FEED_TOKEN?: string;
  readonly BRIDGE_STATE_SECRET?: string;
  readonly SLACK_CLIENT_ID?: string;
  readonly SLACK_CLIENT_SECRET?: string;
  readonly SLACK_SIGNING_SECRET?: string;
  readonly DISCORD_CLIENT_ID?: string;
  readonly DISCORD_CLIENT_SECRET?: string;
  readonly DISCORD_PUBLIC_KEY?: string;
  readonly DISCORD_BOT_TOKEN?: string;
  readonly TELEGRAM_BOT_USERNAME?: string;
  readonly TELEGRAM_BOT_TOKEN?: string;
  readonly TELEGRAM_WEBHOOK_SECRET?: string;
}

export interface PenEntitlementClaims {
  readonly accountId?: string;
  readonly sub?: string;
  readonly jti?: string;
  readonly room?: string;
  readonly scopes?: readonly string[];
  readonly vm?: string;
  readonly tier?: string;
  readonly relayAllowed?: boolean;
  readonly nodeId?: string;
  readonly aud?: string;
  readonly iat?: number;
  readonly nbf?: number;
  readonly exp?: number;
  readonly iss?: string;
}

export interface VerifiedHostIdentity {
  readonly accountId: string;
  readonly nodeId: string;
  readonly jti: string;
  readonly iat: number;
  readonly exp: number;
  readonly scopes: readonly string[];
  readonly tier: string;
  readonly keyId: string;
}

export interface RevocationEvent {
  readonly epoch?: string;
  readonly eventId?: number;
  readonly jti?: string;
  readonly sub?: string;
  readonly nodeId?: string;
  readonly reason?: string;
  readonly revokedAt: string | number;
  readonly expiresAt: string | number;
}

export interface StoredRevocation {
  readonly revocationId: string;
  readonly eventId: number;
  readonly epoch: string;
  readonly jti: string;
  readonly sub: string;
  readonly nodeId: string;
  readonly revokedAt: number;
  readonly expiresAt: number;
  readonly reason: string;
}

export interface ChannelBindingRow {
  readonly platform: Platform;
  readonly external_scope_id: string;
  readonly account_id: string;
  readonly host_node_id: string;
  readonly connection_id: string;
  readonly status: "active" | "revoked";
  readonly version: number;
  readonly bound_at: number;
  readonly updated_at: number;
}

export interface NormalizedAttachmentRef {
  readonly id?: string;
  readonly fileId?: string;
  readonly fileName?: string;
  readonly mimeType?: string;
  readonly sizeBytes?: number;
  readonly directUrl?: string;
  readonly managedDownloadUnsupported?: boolean;
}

export interface NormalizedInboundEvent {
  readonly platform: Platform;
  readonly kind:
    | "message"
    | "interaction"
    | "slash_command"
    | "agent_session_stopped"
    | "app_uninstalled"
    | "tokens_revoked"
    | "telegram_bound"
    | "managed_bot_created";
  readonly externalScopeId: string;
  readonly guildId?: string;
  readonly isDirectMessage?: boolean;
  readonly connectionId: string;
  readonly dedupKey: string;
  readonly eventType?: string;
  readonly channelType?: string;
  readonly channelId?: string;
  readonly channelName?: string;
  readonly chatTitle?: string;
  readonly threadId?: string;
  readonly messageId?: string;
  readonly clientMsgId?: string;
  readonly senderId?: string;
  readonly senderName?: string;
  readonly text?: string;
  readonly interactionId?: string;
  readonly interactionToken?: string;
  readonly applicationId?: string;
  readonly callbackQueryId?: string;
  /** Slack: which button was clicked. The host reads these two under Slack's own names. */
  readonly action_id?: string;
  readonly value?: string;
  readonly blockId?: string;
  readonly actionTs?: string;
  /** Slack: the workspace of the person who clicked, which can differ from the connected one. */
  readonly senderTeamId?: string;
  /** Slack: when the person pressed Stop, and the streamed messages Slack ended for it. */
  readonly eventTs?: string;
  readonly streamingMessageTs?: readonly string[];
  readonly botId?: string;
  readonly appId?: string;
  readonly managedBotId?: string;
  readonly managedBotUsername?: string;
  readonly managedBotName?: string;
  readonly bindingVersion?: number;
  readonly attachments: readonly NormalizedAttachmentRef[];
  readonly receivedAt: number;
}

export type BridgeHostFrame =
  | {
      readonly type: "connected";
      readonly nodeId: string;
      readonly accountId: string;
      readonly expiresAt: number;
    }
  | {
      readonly type: "auth_ok";
      readonly expiresAt: number;
    }
  | {
      readonly type: "pong";
      readonly now: number;
    }
  | {
      readonly type: "inbound_event";
      readonly deliveryId: string;
      readonly event: NormalizedInboundEvent;
    }
  | {
      readonly type: "telegram_deeplink_bound";
      readonly deliveryId: string;
      readonly platform: "telegram";
      readonly connectionId: string;
      readonly dedupKey: string;
      readonly nonce: string;
      readonly handoffCode: string;
      readonly chatId: string;
      readonly telegramUserId: string;
      readonly chatTitle: string;
      readonly botId: string;
      readonly botUsername: string;
      readonly bindingVersion: number;
      readonly boundAt: number;
    }
  | {
      readonly type: "error";
      readonly code: string;
      readonly message: string;
    };

export type BridgeClientFrame =
  | { readonly type: "ping" }
  | { readonly type: "auth_refresh"; readonly token: string }
  | { readonly type: "ack"; readonly dedupKey: string }
  | { readonly type: "delivery_ack"; readonly deliveryId: string }
  | { readonly type: "delivery_nack"; readonly deliveryId: string };

export class BridgeError extends Error {
  readonly status: number;
  readonly code: string;

  constructor(status: number, code: string, message: string) {
    super(message);
    this.name = "BridgeError";
    this.status = status;
    this.code = code;
  }
}

export interface ExecutionContextLike {
  waitUntil(promise: Promise<unknown>): void;
}
