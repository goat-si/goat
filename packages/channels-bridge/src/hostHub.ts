import { ACCOUNT_DELETED_REASON } from "./accountDeletion.ts";
import {
  assertRevocationFresh,
  authenticateHostRequest,
  JwksKeyCache,
  registerHostSessionWithFence,
  verifyEntitlementJws,
  type AuthRuntime,
} from "./auth.ts";
import {
  errorResponse,
  isRecord,
  jsonResponse,
  parseJsonBody,
  randomBase64Url,
  readStringField,
} from "./crypto.ts";
import {
  BridgeError,
  WS_CLOSE_REVOKED,
  WS_CLOSE_STALE_REVOCATION,
  type BridgeClientFrame,
  type BridgeHostFrame,
  type BridgeWebSocket,
  type BridgeWebSocketPair,
  type DurableObjectState,
  type Env,
  type NormalizedInboundEvent,
} from "./types.ts";

const HEARTBEAT_ALARM_INTERVAL_MS = 30_000;
const INFLIGHT_DELIVERY_RETRY_SECS = 30;
const MAX_INTERNAL_DO_BODY_BYTES = 1024 * 1024;

interface ActiveSocketSession {
  readonly sessionId: string;
  readonly ws: BridgeWebSocket;
  readonly accountId: string;
  readonly nodeId: string;
  jti: string;
  iat: number;
  exp: number;
  readonly connectedAt: number;
  readonly inflightDeliverySentAt: Map<string, number>;
  retryPending: boolean;
}

export interface HostHubOptions {
  readonly runtime?: AuthRuntime;
  readonly createWebSocketPair?: () => BridgeWebSocketPair;
  readonly createUpgradeResponse?: (client: BridgeWebSocket) => Response;
}

interface GlobalWebSocketPairCtor {
  new (): { 0: BridgeWebSocket; 1: BridgeWebSocket };
}

function defaultCreateWebSocketPair(): BridgeWebSocketPair {
  const g = globalThis as unknown as { WebSocketPair?: GlobalWebSocketPairCtor };
  if (typeof g.WebSocketPair !== "function") {
    throw new BridgeError(500, "websocket_unavailable", "WebSocketPair is not available in this runtime");
  }
  const pair = new g.WebSocketPair();
  return { client: pair[0], server: pair[1] };
}

function defaultCreateUpgradeResponse(client: BridgeWebSocket): Response {
  const init = { status: 101, webSocket: client } as ResponseInit;
  return new Response(null, init);
}

interface TerminatePayload {
  readonly revocationId?: string;
  readonly jti?: string;
  readonly sub?: string;
  readonly nodeId?: string;
  readonly revokedAt?: number;
  readonly reason?: string;
  readonly sessionIds?: readonly string[];
}

export class HostHub {
  private readonly state: DurableObjectState;
  private readonly env: Env;
  private readonly runtime: AuthRuntime;
  private readonly createPair: () => BridgeWebSocketPair;
  private readonly createUpgradeResp: (client: BridgeWebSocket) => Response;
  private readonly sessions = new Map<BridgeWebSocket, ActiveSocketSession>();

  constructor(state: DurableObjectState, env: Env, options?: HostHubOptions) {
    this.state = state;
    this.env = env;
    this.runtime = options?.runtime ?? {
      nowSec: () => Math.floor(Date.now() / 1000),
      fetch: (input, init) => fetch(input, init),
      jwksCache: new JwksKeyCache(),
    };
    this.createPair = options?.createWebSocketPair ?? defaultCreateWebSocketPair;
    this.createUpgradeResp = options?.createUpgradeResponse ?? defaultCreateUpgradeResponse;
  }

  async fetch(request: Request): Promise<Response> {
    try {
      const url = new URL(request.url);
      if (url.pathname === "/connect" && request.method === "GET") {
        return await this.handleConnect(request);
      }
      if (url.pathname === "/terminate" && request.method === "POST") {
        return await this.handleTerminate(request);
      }
      if (url.pathname === "/deliver" && request.method === "POST") {
        return await this.handleDeliver(request);
      }
      return jsonResponse({ error: "not_found" }, 404);
    } catch (err) {
      return errorResponse(err);
    }
  }

  private sendRaw(ws: BridgeWebSocket, serialized: string): boolean {
    if (ws.readyState !== 1) {
      return false;
    }
    try {
      ws.send(serialized);
      return true;
    } catch {
      return false;
    }
  }

  private sendFrame(ws: BridgeWebSocket, frame: BridgeHostFrame): boolean {
    return this.sendRaw(ws, JSON.stringify(frame));
  }

  private async cleanupSessionRow(sessionId: string): Promise<void> {
    await this.env.DB.prepare("DELETE FROM active_host_sessions WHERE session_id = ?")
      .bind(sessionId)
      .run()
      .catch(() => undefined);
  }

  private async closeSocket(
    ws: BridgeWebSocket,
    code: number,
    reason: string,
  ): Promise<void> {
    const sess = this.sessions.get(ws);
    this.sessions.delete(ws);
    try {
      ws.close(code, reason);
    } catch {
      // Ignore already-closed socket errors.
    }
    if (sess !== undefined) {
      await this.cleanupSessionRow(sess.sessionId);
    }
  }

  private serializePendingPayload(deliveryId: string, payloadJson: string): string | null {
    try {
      const parsed: unknown = JSON.parse(payloadJson);
      if (!isRecord(parsed)) {
        return null;
      }
      if (parsed["deliveryId"] === deliveryId) {
        return payloadJson;
      }
      return JSON.stringify({ ...parsed, deliveryId });
    } catch {
      return null;
    }
  }

  private clearStaleInflight(sess: ActiveSocketSession, nowSec: number): number {
    let cleared = 0;
    for (const [deliveryId, sentAt] of sess.inflightDeliverySentAt.entries()) {
      if (nowSec - sentAt >= INFLIGHT_DELIVERY_RETRY_SECS) {
        sess.inflightDeliverySentAt.delete(deliveryId);
        cleared += 1;
      }
    }
    return cleared;
  }

  private async drainPendingWebhookDeliveries(
    ws: BridgeWebSocket,
    nodeId: string,
    nowSec: number,
  ): Promise<void> {
    const initialSess = this.sessions.get(ws);
    if (initialSess === undefined || ws.readyState !== 1) {
      return;
    }
    this.clearStaleInflight(initialSess, nowSec);

    let rows: {
      readonly results: readonly { readonly delivery_id: string; readonly payload_json: string }[];
    };
    try {
      rows = await this.env.DB.prepare(
        "SELECT delivery_id, payload_json FROM pending_webhook_deliveries " +
          "WHERE node_id = ? AND expires_at > ? ORDER BY created_at ASC, rowid ASC",
      )
        .bind(nodeId, nowSec)
        .all<{ readonly delivery_id: string; readonly payload_json: string }>();
    } catch {
      return;
    }

    let sendFailed = false;
    for (const row of rows.results) {
      const sess = this.sessions.get(ws);
      if (sess === undefined || ws.readyState !== 1) {
        sendFailed = true;
        break;
      }
      const sentAt = sess.inflightDeliverySentAt.get(row.delivery_id);
      if (sentAt !== undefined && nowSec - sentAt < INFLIGHT_DELIVERY_RETRY_SECS) {
        continue;
      }
      const serialized = this.serializePendingPayload(row.delivery_id, row.payload_json);
      if (serialized === null) {
        continue;
      }
      sess.inflightDeliverySentAt.set(row.delivery_id, nowSec);
      if (!this.sendRaw(ws, serialized)) {
        sess.inflightDeliverySentAt.delete(row.delivery_id);
        sendFailed = true;
        break;
      }
    }
    if (!sendFailed) {
      const postSess = this.sessions.get(ws);
      if (postSess !== undefined) {
        postSess.retryPending = false;
      }
    }
  }

  private async scheduleNextAlarm(): Promise<void> {
    if (this.sessions.size === 0) {
      await this.state.storage.deleteAlarm().catch(() => undefined);
      return;
    }
    const nowMs = this.runtime.nowSec() * 1000;
    let nextMs = nowMs + HEARTBEAT_ALARM_INTERVAL_MS;
    for (const sess of this.sessions.values()) {
      const expMs = sess.exp * 1000;
      if (expMs < nextMs) {
        nextMs = expMs;
      }
    }
    await this.state.storage.setAlarm(Math.max(nowMs + 1000, nextMs)).catch(() => undefined);
  }

  private async handleConnect(request: Request): Promise<Response> {
    const identity = await authenticateHostRequest(request, this.env, this.runtime);
    const nowSec = this.runtime.nowSec();
    const sessionId = randomBase64Url(18);

    // Write-then-recheck fence inside the DO before admitting WebSocket traffic.
    const fence = await registerHostSessionWithFence(this.env.DB, sessionId, identity, nowSec);
    if (!fence.admitted) {
      throw new BridgeError(
        401,
        fence.reason ?? "entitlement_revoked",
        "Host session rejected by revocation fence",
      );
    }

    const pair = this.createPair();
    if (typeof pair.server.accept === "function") {
      pair.server.accept();
    }

    const session: ActiveSocketSession = {
      sessionId,
      ws: pair.server,
      accountId: identity.accountId,
      nodeId: identity.nodeId,
      jti: identity.jti,
      iat: identity.iat,
      exp: identity.exp,
      connectedAt: nowSec,
      inflightDeliverySentAt: new Map<string, number>(),
      retryPending: false,
    };
    this.sessions.set(pair.server, session);

    if (typeof pair.server.addEventListener === "function") {
      pair.server.addEventListener("message", (event) => {
        void this.handleClientMessage(pair.server, event.data);
      });
      pair.server.addEventListener("close", () => {
        this.sessions.delete(pair.server);
        void this.cleanupSessionRow(session.sessionId);
      });
    }

    const connectedSent = this.sendFrame(pair.server, {
      type: "connected",
      nodeId: identity.nodeId,
      accountId: identity.accountId,
      expiresAt: identity.exp,
    });
    if (connectedSent) {
      await this.drainPendingWebhookDeliveries(pair.server, identity.nodeId, nowSec);
    } else {
      await this.closeSocket(pair.server, 1011, "send_failed");
    }
    await this.scheduleNextAlarm();

    return this.createUpgradeResp(pair.client);
  }

  async handleClientMessage(ws: BridgeWebSocket, rawData: unknown): Promise<void> {
    const sess = this.sessions.get(ws);
    if (sess === undefined) {
      return;
    }
    const nowSec = this.runtime.nowSec();
    if (nowSec >= sess.exp) {
      await this.closeSocket(ws, WS_CLOSE_REVOKED, "token_expired");
      return;
    }

    if (typeof rawData !== "string") {
      this.sendFrame(ws, {
        type: "error",
        code: "invalid_frame",
        message: "Expected JSON text frame",
      });
      return;
    }

    let parsed: unknown;
    try {
      parsed = JSON.parse(rawData);
    } catch {
      this.sendFrame(ws, {
        type: "error",
        code: "invalid_json",
        message: "Malformed JSON frame",
      });
      return;
    }
    if (!isRecord(parsed)) {
      return;
    }

    const frame = parsed as unknown as BridgeClientFrame;
    if (frame.type === "ping") {
      try {
        await assertRevocationFresh(this.env, nowSec);
      } catch {
        await this.closeSocket(ws, WS_CLOSE_STALE_REVOCATION, "revocation_sync_stale");
        return;
      }
      this.sendFrame(ws, { type: "pong", now: nowSec });
      await this.drainPendingWebhookDeliveries(ws, sess.nodeId, nowSec);
      return;
    }

    if (frame.type === "auth_refresh") {
      try {
        await assertRevocationFresh(this.env, nowSec);
      } catch {
        await this.closeSocket(ws, WS_CLOSE_STALE_REVOCATION, "revocation_sync_stale");
        return;
      }
      const token = readStringField(parsed, "token")?.trim() ?? "";
      let refreshed;
      try {
        refreshed = await verifyEntitlementJws(token, this.env, this.runtime);
      } catch (err) {
        const code = err instanceof BridgeError ? err.code : "invalid_refresh";
        await this.closeSocket(ws, WS_CLOSE_REVOKED, code);
        return;
      }
      if (refreshed.nodeId !== sess.nodeId || refreshed.accountId !== sess.accountId) {
        await this.closeSocket(ws, WS_CLOSE_REVOKED, "identity_mismatch");
        return;
      }
      const fence = await registerHostSessionWithFence(
        this.env.DB,
        sess.sessionId,
        refreshed,
        nowSec,
      );
      if (!fence.admitted) {
        await this.closeSocket(ws, WS_CLOSE_REVOKED, fence.reason ?? "entitlement_revoked");
        return;
      }
      sess.jti = refreshed.jti;
      sess.iat = refreshed.iat;
      sess.exp = refreshed.exp;
      this.sendFrame(ws, { type: "auth_ok", expiresAt: refreshed.exp });
      await this.scheduleNextAlarm();
      return;
    }

    if (frame.type === "delivery_ack") {
      const deliveryId = readStringField(parsed, "deliveryId")?.trim() ?? "";
      if (deliveryId.length === 0) {
        this.sendFrame(ws, {
          type: "error",
          code: "invalid_delivery_ack",
          message: "delivery_ack requires a non-empty deliveryId",
        });
        return;
      }
      try {
        await this.env.DB.prepare(
          "DELETE FROM pending_webhook_deliveries WHERE delivery_id = ? AND node_id = ?",
        )
          .bind(deliveryId, sess.nodeId)
          .run();
        for (const candidate of this.sessions.values()) {
          if (candidate.nodeId === sess.nodeId) {
            candidate.inflightDeliverySentAt.delete(deliveryId);
          }
        }
      } catch {
        // Leave row in D1 so it can be redelivered or re-acked safely.
      }
      return;
    }

    if (frame.type === "delivery_nack") {
      const deliveryId = readStringField(parsed, "deliveryId")?.trim() ?? "";
      if (deliveryId.length === 0) {
        this.sendFrame(ws, {
          type: "error",
          code: "invalid_delivery_nack",
          message: "delivery_nack requires a non-empty deliveryId",
        });
        return;
      }
      for (const candidate of this.sessions.values()) {
        if (candidate.nodeId === sess.nodeId) {
          candidate.inflightDeliverySentAt.delete(deliveryId);
          candidate.retryPending = true;
        }
      }
      return;
    }
  }

  private matchesTermination(
    sess: ActiveSocketSession,
    payload: TerminatePayload,
  ): boolean {
    const jti = payload.jti?.trim() ?? "";
    const sub = payload.sub?.trim() ?? "";
    const nodeId = payload.nodeId?.trim() ?? "";
    const revokedAt = typeof payload.revokedAt === "number" ? payload.revokedAt : Number.MAX_SAFE_INTEGER;

    if (jti.length > 0 && sess.jti === jti) {
      return true;
    }
    if (sub.length > 0 && sess.accountId === sub) {
      if (payload.reason === ACCOUNT_DELETED_REASON || sess.iat <= 0 || sess.iat <= revokedAt) {
        return true;
      }
    }
    if (nodeId.length > 0 && sess.nodeId === nodeId) {
      if (sess.iat <= 0 || sess.iat <= revokedAt) {
        return true;
      }
    }
    return false;
  }

  private async handleTerminate(request: Request): Promise<Response> {
    const body = await parseJsonBody<TerminatePayload>(request, MAX_INTERNAL_DO_BODY_BYTES);
    const toClose: BridgeWebSocket[] = [];
    for (const [ws, sess] of this.sessions.entries()) {
      if (this.matchesTermination(sess, body)) {
        toClose.push(ws);
      }
    }
    const reason = body.reason && body.reason.length > 0 ? `revoked:${body.reason}` : "revoked";
    for (const ws of toClose) {
      await this.closeSocket(ws, WS_CLOSE_REVOKED, reason);
    }
    const liveSessionIds = new Set<string>();
    for (const sess of this.sessions.values()) {
      liveSessionIds.add(sess.sessionId);
    }
    if (Array.isArray(body.sessionIds)) {
      for (const sid of body.sessionIds) {
        if (typeof sid === "string" && sid.length > 0 && !liveSessionIds.has(sid)) {
          await this.cleanupSessionRow(sid);
        }
      }
    }
    if (body.nodeId && body.nodeId.length > 0 && this.sessions.size === 0) {
      await this.env.DB.prepare("DELETE FROM active_host_sessions WHERE node_id = ?")
        .bind(body.nodeId)
        .run()
        .catch(() => undefined);
    }
    return jsonResponse({ ok: true, closedCount: toClose.length });
  }

  private async handleDeliver(request: Request): Promise<Response> {
    const raw = await parseJsonBody<unknown>(request, MAX_INTERNAL_DO_BODY_BYTES);
    if (!isRecord(raw)) {
      throw new BridgeError(400, "invalid_deliver_payload", "Expected JSON object body");
    }
    const rawDeliveryId = readStringField(raw, "deliveryId")?.trim() ?? "";
    const deliveryId = rawDeliveryId.length > 0 ? rawDeliveryId : randomBase64Url(18);
    const frame: BridgeHostFrame =
      raw["type"] === "inbound_event" || raw["type"] === "telegram_deeplink_bound"
        ? ({ ...raw, deliveryId } as unknown as BridgeHostFrame)
        : { type: "inbound_event", deliveryId, event: raw as unknown as NormalizedInboundEvent };
    const nowSec = this.runtime.nowSec();
    const expired: BridgeWebSocket[] = [];
    const live: [BridgeWebSocket, ActiveSocketSession][] = [];
    for (const [ws, sess] of this.sessions.entries()) {
      if (nowSec >= sess.exp) {
        expired.push(ws);
      } else {
        live.push([ws, sess]);
      }
    }
    for (const ws of expired) {
      await this.closeSocket(ws, WS_CLOSE_REVOKED, "token_expired");
    }
    if (live.length === 0) {
      return jsonResponse({ ok: true, delivered: false, reason: "host_offline" }, 202);
    }
    let deliveredCount = 0;
    const failedSockets: BridgeWebSocket[] = [];
    const socketsToRedeliver: [BridgeWebSocket, string][] = [];
    for (const [ws, sess] of live) {
      const cleared = this.clearStaleInflight(sess, nowSec);
      const needsRedeliver = cleared > 0 || sess.retryPending;
      if (this.sendFrame(ws, frame)) {
        sess.inflightDeliverySentAt.set(deliveryId, nowSec);
        deliveredCount += 1;
        if (needsRedeliver) {
          socketsToRedeliver.push([ws, sess.nodeId]);
        }
      } else {
        failedSockets.push(ws);
      }
    }
    for (const ws of failedSockets) {
      await this.closeSocket(ws, 1011, "send_failed");
    }
    for (const [ws, nodeId] of socketsToRedeliver) {
      await this.drainPendingWebhookDeliveries(ws, nodeId, nowSec);
    }
    if (deliveredCount === 0) {
      return jsonResponse({ ok: true, delivered: false, reason: "send_failed" }, 202);
    }
    return jsonResponse({ ok: true, delivered: true, recipients: deliveredCount });
  }

  async alarm(): Promise<void> {
    const nowSec = this.runtime.nowSec();
    try {
      await assertRevocationFresh(this.env, nowSec);
    } catch {
      const allSockets = [...this.sessions.keys()];
      for (const ws of allSockets) {
        await this.closeSocket(ws, WS_CLOSE_STALE_REVOCATION, "revocation_sync_stale");
      }
      return;
    }

    const expired: BridgeWebSocket[] = [];
    const nodeIds = new Set<string>();
    for (const [ws, sess] of this.sessions.entries()) {
      if (nowSec >= sess.exp) {
        expired.push(ws);
      } else {
        nodeIds.add(sess.nodeId);
      }
    }
    for (const ws of expired) {
      await this.closeSocket(ws, WS_CLOSE_REVOKED, "token_expired");
    }

    for (const nodeId of nodeIds) {
      const pending = await this.env.DB.prepare(
        "SELECT pt.revocation_id, r.jti, r.sub, r.node_id, r.revoked_at, r.reason " +
          "FROM pending_terminations pt " +
          "INNER JOIN revocations r ON r.revocation_id = pt.revocation_id " +
          "WHERE pt.node_id = ? AND r.expires_at > ?",
      )
        .bind(nodeId, nowSec)
        .all<{
          readonly revocation_id: string;
          readonly jti: string;
          readonly sub: string;
          readonly node_id: string;
          readonly revoked_at: number;
          readonly reason: string;
        }>();

      for (const row of pending.results) {
        const matched: BridgeWebSocket[] = [];
        for (const [ws, sess] of this.sessions.entries()) {
          if (
            this.matchesTermination(sess, {
              revocationId: row.revocation_id,
              jti: row.jti,
              sub: row.sub,
              nodeId: row.node_id,
              revokedAt: row.revoked_at,
              reason: row.reason,
            })
          ) {
            matched.push(ws);
          }
        }
        for (const ws of matched) {
          await this.closeSocket(ws, WS_CLOSE_REVOKED, row.reason || "revoked");
        }
        await this.env.DB.prepare(
          "DELETE FROM pending_terminations WHERE node_id = ? AND revocation_id = ?",
        )
          .bind(nodeId, row.revocation_id)
          .run();
      }
    }

    const remainingSockets = [...this.sessions.entries()];
    for (const [ws, sess] of remainingSockets) {
      await this.drainPendingWebhookDeliveries(ws, sess.nodeId, nowSec);
    }

    await this.scheduleNextAlarm();
  }
}
