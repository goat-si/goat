import {
  constantTimeEqualText,
  hexEncode,
  hmacSha256,
  randomBase64Url,
} from "./crypto.ts";
import {
  BridgeError,
  type BridgeHostFrame,
  type ChannelBindingRow,
  type D1Database,
  type D1PreparedStatement,
  type Env,
  type FetchLike,
  type NormalizedInboundEvent,
  type Platform,
} from "./types.ts";

export const WEBHOOK_TIMESTAMP_WINDOW_SECS = 300;
export const WEBHOOK_DEDUP_TTL_SECS = 24 * 3600;
export const PENDING_WEBHOOK_DELIVERY_TTL_SECS = 24 * 3600;

export interface WebhookRuntime {
  readonly nowSec: () => number;
  readonly fetch?: FetchLike;
}

export interface DeliveryPushOptions {
  readonly pushTimeoutMs?: number;
  readonly waitUntil?: (promise: Promise<unknown>) => void;
}

export type DeliverableBridgeHostFrame = Extract<BridgeHostFrame, { readonly deliveryId: string }>;

export async function isWebhookDedupRecorded(db: D1Database, dedupKey: string): Promise<boolean> {
  const row = await db
    .prepare("SELECT dedup_key FROM webhook_dedup WHERE dedup_key = ?")
    .bind(dedupKey)
    .first<{ readonly dedup_key: string }>();
  return row !== null;
}

export function prepareStrictWebhookDedup(
  db: D1Database,
  dedupKey: string,
  platform: Platform,
  nowSec: number,
): D1PreparedStatement {
  return db
    .prepare("INSERT INTO webhook_dedup (dedup_key, platform, expires_at) VALUES (?, ?, ?)")
    .bind(dedupKey, platform, nowSec + WEBHOOK_DEDUP_TTL_SECS);
}

export async function lookupActiveBinding(
  db: D1Database,
  platform: Platform,
  externalScopeId: string,
): Promise<ChannelBindingRow | null> {
  return db
    .prepare(
      "SELECT platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at " +
        "FROM channel_bindings WHERE platform = ? AND external_scope_id = ? AND status = 'active'",
    )
    .bind(platform, externalScopeId)
    .first<ChannelBindingRow>();
}

export async function lookupAnyBinding(
  db: D1Database,
  platform: Platform,
  externalScopeId: string,
): Promise<ChannelBindingRow | null> {
  return db
    .prepare(
      "SELECT platform, external_scope_id, account_id, host_node_id, connection_id, status, version, bound_at, updated_at " +
        "FROM channel_bindings WHERE platform = ? AND external_scope_id = ?",
    )
    .bind(platform, externalScopeId)
    .first<ChannelBindingRow>();
}

/** The binding a delivery is queued for. */
export type DeliveryBinding = Pick<
  ChannelBindingRow,
  "platform" | "external_scope_id" | "account_id" | "host_node_id"
>;

/**
 * Queues a frame for the binding's host. When the account no longer has the binding (it was deleted after the webhook
 * looked it up), the subquery is NULL and the NOT NULL column aborts the whole batch, so nothing is stored.
 */
export function preparePendingWebhookDelivery(
  db: D1Database,
  binding: DeliveryBinding,
  platform: Platform,
  frame: DeliverableBridgeHostFrame,
  nowSec: number,
): D1PreparedStatement {
  return db
    .prepare(
      "INSERT INTO pending_webhook_deliveries (delivery_id, node_id, platform, payload_json, created_at, expires_at, account_id) " +
        "VALUES (?, ?, ?, ?, ?, ?, " +
        "(SELECT account_id FROM channel_bindings WHERE platform = ? AND external_scope_id = ? AND account_id = ?))",
    )
    .bind(
      frame.deliveryId,
      binding.host_node_id,
      platform,
      JSON.stringify(frame),
      nowSec,
      nowSec + PENDING_WEBHOOK_DELIVERY_TTL_SECS,
      binding.platform,
      binding.external_scope_id,
      binding.account_id,
    );
}

export async function pushFrameToHostHub(
  env: Env,
  hostNodeId: string,
  frame: DeliverableBridgeHostFrame,
): Promise<{ readonly delivered: boolean; readonly queued: boolean }> {
  try {
    const id = env.HOST_HUB.idFromName(hostNodeId);
    const stub = env.HOST_HUB.get(id);
    const resp = await stub.fetch("https://host-hub/deliver", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify(frame),
    });
    if (resp.status === 200) {
      return { delivered: true, queued: false };
    }
  } catch {
    // Row is already durably persisted in pending_webhook_deliveries; DO alarm/reconnect will drain it.
  }
  return { delivered: false, queued: true };
}

async function awaitPushWithBudget(
  pushPromise: Promise<{ readonly delivered: boolean; readonly queued: boolean }>,
  options?: DeliveryPushOptions,
): Promise<{ readonly delivered: boolean; readonly queued: boolean; readonly timedOut: boolean }> {
  const timeoutMs = options?.pushTimeoutMs;
  if (timeoutMs === undefined || timeoutMs <= 0) {
    const res = await pushPromise;
    return { ...res, timedOut: false };
  }
  let timer: ReturnType<typeof setTimeout> | undefined;
  const timedOut = new Promise<{
    readonly delivered: boolean;
    readonly queued: boolean;
    readonly timedOut: boolean;
  }>((resolve) => {
    timer = setTimeout(() => resolve({ delivered: false, queued: true, timedOut: true }), timeoutMs);
  });
  try {
    const res = await Promise.race([
      pushPromise.then((r) => ({ ...r, timedOut: false })),
      timedOut,
    ]);
    if (res.timedOut) {
      options?.waitUntil?.(pushPromise.catch(() => undefined));
    }
    return res;
  } finally {
    if (timer !== undefined) {
      clearTimeout(timer);
    }
  }
}

export interface WebhookDeliveryResult {
  readonly duplicate: boolean;
  readonly delivered: boolean;
  readonly queued: boolean;
  readonly timedOut?: boolean;
  /** The account lost the binding while the webhook was handled: nothing was stored or sent. */
  readonly unbound?: boolean;
}

export async function commitAtomicWebhookDelivery(
  env: Env,
  binding: DeliveryBinding,
  platform: Platform,
  dedupKey: string,
  frame: DeliverableBridgeHostFrame,
  nowSec: number,
  extraStmts: readonly D1PreparedStatement[] = [],
  options?: DeliveryPushOptions,
): Promise<WebhookDeliveryResult> {
  try {
    await env.DB.batch([
      prepareStrictWebhookDedup(env.DB, dedupKey, platform, nowSec),
      ...extraStmts,
      preparePendingWebhookDelivery(env.DB, binding, platform, frame, nowSec),
    ]);
  } catch (err) {
    const msg = err instanceof Error ? err.message : "";
    if (msg.includes("UNIQUE") && msg.includes("webhook_dedup")) {
      return { duplicate: true, delivered: false, queued: false };
    }
    const alreadyRecorded = await isWebhookDedupRecorded(env.DB, dedupKey).catch(() => false);
    if (alreadyRecorded) {
      return { duplicate: true, delivered: false, queued: false };
    }
    const current = await lookupAnyBinding(env.DB, binding.platform, binding.external_scope_id).catch(
      () => binding,
    );
    if (current?.account_id !== binding.account_id) {
      return { duplicate: false, delivered: false, queued: false, unbound: true };
    }
    throw new BridgeError(
      503,
      "delivery_unavailable",
      "Failed to atomically commit webhook delivery",
    );
  }
  const pushed = await awaitPushWithBudget(pushFrameToHostHub(env, binding.host_node_id, frame), options);
  return {
    duplicate: false,
    delivered: pushed.delivered,
    queued: pushed.queued,
    ...(pushed.timedOut ? { timedOut: true } : {}),
  };
}

export async function deliverToHostHub(
  env: Env,
  binding: DeliveryBinding,
  event: NormalizedInboundEvent,
  nowSec: number,
  extraStmts: readonly D1PreparedStatement[] = [],
  options?: DeliveryPushOptions,
): Promise<WebhookDeliveryResult> {
  const deliveryId = randomBase64Url(18);
  return commitAtomicWebhookDelivery(
    env,
    binding,
    event.platform,
    event.dedupKey,
    { type: "inbound_event", deliveryId, event },
    nowSec,
    extraStmts,
    options,
  );
}

export async function verifySlackSignature(
  request: Request,
  rawBody: string,
  env: Env,
  nowSec: number,
): Promise<void> {
  const secret = env.SLACK_SIGNING_SECRET?.trim() ?? "";
  if (secret.length === 0) {
    throw new BridgeError(503, "slack_unconfigured", "SLACK_SIGNING_SECRET is not configured");
  }
  const tsHeader = request.headers.get("x-slack-request-timestamp")?.trim() ?? "";
  const sigHeader = request.headers.get("x-slack-signature")?.trim() ?? "";
  if (tsHeader.length === 0 || sigHeader.length === 0) {
    throw new BridgeError(401, "invalid_signature", "Missing Slack signature headers");
  }
  if (!/^\d+$/.test(tsHeader)) {
    throw new BridgeError(401, "timestamp_out_of_window", "Invalid Slack timestamp");
  }
  const ts = Number.parseInt(tsHeader, 10);
  if (Math.abs(nowSec - ts) > WEBHOOK_TIMESTAMP_WINDOW_SECS) {
    throw new BridgeError(401, "timestamp_out_of_window", "Slack signature timestamp outside 300s window");
  }
  const mac = await hmacSha256(secret, `v0:${tsHeader}:${rawBody}`);
  const expected = `v0=${hexEncode(mac)}`;
  if (!constantTimeEqualText(sigHeader, expected)) {
    throw new BridgeError(401, "invalid_signature", "Invalid Slack request signature");
  }
}
