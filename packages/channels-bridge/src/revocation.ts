import { ACCOUNT_DELETED_REASON, prepareAccountPurge } from "./accountDeletion.ts";
import {
  constantTimeEqualText,
  isRecord,
  jsonResponse,
  parseJsonBody,
  readStringField,
} from "./crypto.ts";
import {
  BridgeError,
  DEFAULT_REVOCATION_STALENESS_SECS,
  MAX_REVOCATION_BODY_BYTES,
  type D1Database,
  type Env,
  type FetchLike,
  type RevocationEvent,
  type StoredRevocation,
  type VerifiedHostIdentity,
} from "./types.ts";

const REVOCATION_AUTH_HEADER = "x-goat-revocation-authorization";
// Pages drained per sync. While a sync has pages left, last_synced_at stays NULL, so the
// freshness gate fails closed until the whole backlog is in.
const MAX_FEED_PAGES_PER_SYNC = 20;

export interface RevocationRuntime {
  readonly nowSec: () => number;
  readonly fetch: FetchLike;
}

interface RevocationMatchRow {
  readonly jti: string;
  readonly sub: string;
  readonly node_id: string;
  readonly revoked_at: number;
  readonly expires_at: number;
  readonly reason: string;
}

interface PendingTerminationRow {
  readonly node_id: string;
  readonly revocation_id: string;
  readonly event_id: number;
  readonly epoch: string;
  readonly jti: string;
  readonly sub: string;
  readonly target_node_id: string;
  readonly revoked_at: number;
  readonly expires_at: number;
  readonly reason: string;
}

interface RevocationSyncMetaRow {
  readonly epoch: string;
  readonly last_event_id: number;
  readonly last_synced_at: number | null;
}

export function requireRevocationConfig(env: Env): {
  readonly pushSecret: string;
  readonly feedUrl: string;
  readonly feedToken: string;
  readonly maxStalenessSecs: number;
} {
  const pushSecret = env.REVOCATION_PUSH_SECRET?.trim() ?? "";
  const feedUrl = env.REVOCATION_FEED_URL?.trim() ?? "";
  const feedToken = env.REVOCATION_FEED_TOKEN?.trim() ?? "";
  if (pushSecret.length === 0 || feedUrl.length === 0 || feedToken.length === 0) {
    throw new BridgeError(
      503,
      "revocation_unconfigured",
      "Bridge revocation feed and push secret must be configured",
    );
  }
  const parsedMax = Number.parseInt(env.MAX_REVOCATION_STALENESS_SECS ?? "", 10);
  const maxStalenessSecs =
    Number.isFinite(parsedMax) && parsedMax > 0
      ? parsedMax
      : DEFAULT_REVOCATION_STALENESS_SECS;
  return { pushSecret, feedUrl, feedToken, maxStalenessSecs };
}

export async function assertRevocationFresh(env: Env, nowSec: number): Promise<void> {
  const cfg = requireRevocationConfig(env);
  let row: { last_synced_at: number | null } | null;
  try {
    row = await env.DB.prepare(
      "SELECT last_synced_at FROM revocation_sync_meta WHERE id = 1",
    ).first<{ last_synced_at: number | null }>();
  } catch {
    throw new BridgeError(
      503,
      "revocation_sync_stale",
      "Unable to verify revocation sync freshness",
    );
  }
  if (row === null || row.last_synced_at === null) {
    throw new BridgeError(
      503,
      "revocation_sync_stale",
      "Revocation feed has not completed initial synchronization",
    );
  }
  if (nowSec - row.last_synced_at > cfg.maxStalenessSecs) {
    throw new BridgeError(
      503,
      "revocation_sync_stale",
      "Revocation synchronization is stale",
    );
  }
}

function revocationMatchesIdentity(
  row: RevocationMatchRow,
  identity: Pick<VerifiedHostIdentity, "accountId" | "nodeId" | "jti" | "iat">,
  nowSec: number,
): boolean {
  if (row.expires_at <= nowSec) {
    return false;
  }
  if (identity.jti.length > 0 && row.jti === identity.jti) {
    return true;
  }
  if (row.sub.length > 0 && row.sub === identity.accountId) {
    // Deletion is final: it ends every entitlement of the account whatever its issue time, as on the relays.
    if (row.reason === ACCOUNT_DELETED_REASON || identity.iat <= 0 || identity.iat <= row.revoked_at) {
      return true;
    }
  }
  if (row.node_id.length > 0 && row.node_id === identity.nodeId) {
    if (identity.iat <= 0 || identity.iat <= row.revoked_at) {
      return true;
    }
  }
  return false;
}

export async function isIdentityRevoked(
  db: D1Database,
  identity: Pick<VerifiedHostIdentity, "accountId" | "nodeId" | "jti" | "iat">,
  nowSec: number,
): Promise<boolean> {
  let result: { readonly results: readonly RevocationMatchRow[] };
  try {
    result = await db
      .prepare(
        "SELECT jti, sub, node_id, revoked_at, expires_at, reason FROM revocations " +
          "WHERE expires_at > ? AND ((jti != '' AND jti = ?) OR (sub != '' AND sub = ?) OR (node_id != '' AND node_id = ?))",
      )
      .bind(nowSec, identity.jti, identity.accountId, identity.nodeId)
      .all<RevocationMatchRow>();
  } catch {
    throw new BridgeError(
      503,
      "revocation_sync_stale",
      "Failed to query revocation state",
    );
  }
  return result.results.some((row) => revocationMatchesIdentity(row, identity, nowSec));
}

function parseTimestampSec(value: string | number | undefined): number | null {
  if (typeof value === "number" && Number.isFinite(value)) {
    return Math.floor(value);
  }
  if (typeof value === "string" && value.trim().length > 0) {
    const asNum = Number(value);
    if (Number.isFinite(asNum)) {
      return Math.floor(asNum);
    }
    const ms = Date.parse(value);
    if (Number.isFinite(ms)) {
      return Math.floor(ms / 1000);
    }
  }
  return null;
}

export async function ingestRevocationEvent(
  db: D1Database,
  ev: RevocationEvent,
  nowSec: number,
): Promise<StoredRevocation> {
  const jti = typeof ev.jti === "string" ? ev.jti.trim() : "";
  const sub = typeof ev.sub === "string" ? ev.sub.trim() : "";
  const nodeId = typeof ev.nodeId === "string" ? ev.nodeId.trim() : "";
  if (jti.length === 0 && sub.length === 0 && nodeId.length === 0) {
    throw new BridgeError(
      400,
      "empty_revocation_target",
      "Revocation event requires at least one of jti, sub, or nodeId",
    );
  }
  const expiresAt = parseTimestampSec(ev.expiresAt);
  if (expiresAt === null || expiresAt <= nowSec) {
    throw new BridgeError(
      400,
      "revocation_expired",
      "Revocation event expiresAt is missing or already expired",
    );
  }
  const revokedAt = parseTimestampSec(ev.revokedAt) ?? nowSec;
  const epoch = typeof ev.epoch === "string" ? ev.epoch.trim() : "";
  const eventId =
    typeof ev.eventId === "number" && Number.isInteger(ev.eventId) && ev.eventId > 0
      ? ev.eventId
      : 0;
  const reason = typeof ev.reason === "string" ? ev.reason.slice(0, 128) : "";
  const revocationId =
    eventId > 0
      ? `${epoch || "default"}:${eventId}`
      : `push:${jti}:${sub}:${nodeId}:${revokedAt}:${expiresAt}`;

  const store = db
    .prepare(
      "INSERT INTO revocations (revocation_id, event_id, epoch, jti, sub, node_id, revoked_at, expires_at, reason) " +
        "VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?) " +
        "ON CONFLICT(revocation_id) DO UPDATE SET revoked_at = MAX(revoked_at, excluded.revoked_at), expires_at = MAX(expires_at, excluded.expires_at), reason = excluded.reason",
    )
    .bind(revocationId, eventId, epoch, jti, sub, nodeId, revokedAt, expiresAt, reason);
  if (reason === ACCOUNT_DELETED_REASON && sub.length > 0) {
    await db.batch([store, ...prepareAccountPurge(db, sub)]);
  } else {
    await store.run();
  }

  return {
    revocationId,
    eventId,
    epoch,
    jti,
    sub,
    nodeId,
    revokedAt,
    expiresAt,
    reason,
  };
}

async function dispatchTerminateToNode(
  env: Env,
  nodeId: string,
  rev: StoredRevocation,
  sessionIds: readonly string[] = [],
): Promise<boolean> {
  try {
    const id = env.HOST_HUB.idFromName(nodeId);
    const stub = env.HOST_HUB.get(id);
    const resp = await stub.fetch("https://host-hub/terminate", {
      method: "POST",
      headers: { "content-type": "application/json" },
      body: JSON.stringify({
        revocationId: rev.revocationId,
        jti: rev.jti,
        sub: rev.sub,
        nodeId: rev.nodeId,
        revokedAt: rev.revokedAt,
        reason: rev.reason,
        ...(sessionIds.length > 0 ? { sessionIds } : {}),
      }),
    });
    return resp.ok;
  } catch {
    return false;
  }
}

export async function fanOutRevocation(
  env: Env,
  rev: StoredRevocation,
  nowSec: number,
): Promise<{ readonly matchedNodes: number; readonly ackedNodes: number }> {
  const matched = await env.DB.prepare(
    "SELECT session_id, node_id FROM active_host_sessions " +
      "WHERE (? != '' AND node_id = ?) OR (? != '' AND account_id = ?) OR (? != '' AND jti = ?)",
  )
    .bind(rev.nodeId, rev.nodeId, rev.sub, rev.sub, rev.jti, rev.jti)
    .all<{ readonly session_id: string; readonly node_id: string }>();

  const sessionsByNode = new Map<string, string[]>();
  for (const row of matched.results) {
    const list = sessionsByNode.get(row.node_id) ?? [];
    list.push(row.session_id);
    sessionsByNode.set(row.node_id, list);
  }
  if (rev.nodeId.length > 0 && !sessionsByNode.has(rev.nodeId)) {
    sessionsByNode.set(rev.nodeId, []);
  }

  let ackedNodes = 0;
  for (const [targetNodeId, sessionIds] of sessionsByNode.entries()) {
    await env.DB.prepare(
      "INSERT INTO pending_terminations (node_id, revocation_id, attempts, created_at) " +
        "VALUES (?, ?, 0, ?) ON CONFLICT(node_id, revocation_id) DO NOTHING",
    )
      .bind(targetNodeId, rev.revocationId, nowSec)
      .run();

    const acked = await dispatchTerminateToNode(env, targetNodeId, rev, sessionIds);
    if (acked) {
      ackedNodes += 1;
      await env.DB.prepare(
        "DELETE FROM pending_terminations WHERE node_id = ? AND revocation_id = ?",
      )
        .bind(targetNodeId, rev.revocationId)
        .run();
    } else {
      await env.DB.prepare(
        "UPDATE pending_terminations SET attempts = attempts + 1 WHERE node_id = ? AND revocation_id = ?",
      )
        .bind(targetNodeId, rev.revocationId)
        .run();
    }
  }

  return { matchedNodes: sessionsByNode.size, ackedNodes };
}

export async function retryPendingTerminations(
  env: Env,
  nowSec: number,
): Promise<{ readonly retried: number; readonly cleared: number }> {
  const rows = await env.DB.prepare(
    "SELECT pt.node_id, pt.revocation_id, r.event_id, r.epoch, r.jti, r.sub, " +
      "r.node_id AS target_node_id, r.revoked_at, r.expires_at, r.reason " +
      "FROM pending_terminations pt " +
      "INNER JOIN revocations r ON r.revocation_id = pt.revocation_id",
  ).all<PendingTerminationRow>();

  let cleared = 0;
  for (const row of rows.results) {
    if (row.expires_at <= nowSec) {
      await env.DB.prepare(
        "DELETE FROM pending_terminations WHERE node_id = ? AND revocation_id = ?",
      )
        .bind(row.node_id, row.revocation_id)
        .run();
      cleared += 1;
      continue;
    }
    const rev: StoredRevocation = {
      revocationId: row.revocation_id,
      eventId: row.event_id,
      epoch: row.epoch,
      jti: row.jti,
      sub: row.sub,
      nodeId: row.target_node_id,
      revokedAt: row.revoked_at,
      expiresAt: row.expires_at,
      reason: row.reason,
    };
    const acked = await dispatchTerminateToNode(env, row.node_id, rev);
    if (acked) {
      cleared += 1;
      await env.DB.prepare(
        "DELETE FROM pending_terminations WHERE node_id = ? AND revocation_id = ?",
      )
        .bind(row.node_id, row.revocation_id)
        .run();
    } else {
      await env.DB.prepare(
        "UPDATE pending_terminations SET attempts = attempts + 1 WHERE node_id = ? AND revocation_id = ?",
      )
        .bind(row.node_id, row.revocation_id)
        .run();
    }
  }
  return { retried: rows.results.length, cleared };
}

function verifyRevocationControlBearer(request: Request, expectedSecret: string): void {
  const header = request.headers.get(REVOCATION_AUTH_HEADER)?.trim() ?? "";
  if (header.length <= 7 || header.slice(0, 7).toLowerCase() !== "bearer ") {
    throw new BridgeError(401, "unauthorized_revocation_push", "Missing revocation authorization");
  }
  const presented = header.slice(7).trim();
  if (!constantTimeEqualText(presented, expectedSecret)) {
    throw new BridgeError(401, "unauthorized_revocation_push", "Invalid revocation authorization");
  }
}

export async function handleRevocationPush(
  request: Request,
  env: Env,
  runtime: RevocationRuntime,
): Promise<Response> {
  const cfg = requireRevocationConfig(env);
  verifyRevocationControlBearer(request, cfg.pushSecret);

  const body = await parseJsonBody<unknown>(request, MAX_REVOCATION_BODY_BYTES);
  const events: RevocationEvent[] = [];
  if (isRecord(body) && Array.isArray(body["events"])) {
    for (const item of body["events"]) {
      if (isRecord(item)) {
        events.push(item as unknown as RevocationEvent);
      }
    }
  } else if (isRecord(body)) {
    events.push(body as unknown as RevocationEvent);
  } else {
    throw new BridgeError(400, "invalid_revocation_payload", "Expected revocation event JSON");
  }

  if (events.length === 0) {
    throw new BridgeError(400, "empty_revocation_batch", "At least one revocation event is required");
  }

  const nowSec = runtime.nowSec();
  let ingested = 0;
  let totalMatched = 0;
  let totalAcked = 0;
  for (const ev of events) {
    const stored = await ingestRevocationEvent(env.DB, ev, nowSec);
    ingested += 1;
    const fanOut = await fanOutRevocation(env, stored, nowSec);
    totalMatched += fanOut.matchedNodes;
    totalAcked += fanOut.ackedNodes;
  }

  return jsonResponse({
    ok: true,
    ingested,
    matchedNodes: totalMatched,
    ackedNodes: totalAcked,
  });
}

export async function syncRevocationFeed(
  env: Env,
  runtime: RevocationRuntime,
): Promise<{ readonly ingested: number; readonly cursor: number; readonly epoch: string }> {
  const cfg = requireRevocationConfig(env);
  const nowSec = runtime.nowSec();
  const meta = await env.DB.prepare(
    "SELECT epoch, last_event_id, last_synced_at FROM revocation_sync_meta WHERE id = 1",
  ).first<RevocationSyncMetaRow>();

  let cursor = meta?.last_event_id ?? 0;
  const storedEpoch = meta?.epoch ?? "";

  const fetchBatch = async (afterId: number): Promise<{
    readonly epoch: string;
    readonly latestEventId: number;
    readonly hasMore: boolean;
    readonly events: readonly RevocationEvent[];
  }> => {
    const url = new URL(cfg.feedUrl);
    url.searchParams.set("afterEventId", String(afterId));
    const resp = await runtime.fetch(url.toString(), {
      method: "GET",
      headers: {
        accept: "application/json",
        "x-goat-revocation-authorization": `Bearer ${cfg.feedToken}`,
      },
    });
    if (!resp.ok) {
      throw new BridgeError(502, "revocation_feed_error", `Revocation feed HTTP ${resp.status}`);
    }
    const raw: unknown = await resp.json();
    if (!isRecord(raw)) {
      throw new BridgeError(502, "revocation_feed_error", "Invalid revocation feed response");
    }
    const epoch = readStringField(raw, "epoch") ?? "";
    const latestRaw = raw["latestEventId"];
    const latestEventId =
      typeof latestRaw === "number" && Number.isInteger(latestRaw) && latestRaw >= 0
        ? latestRaw
        : afterId;
    const rawEvents = Array.isArray(raw["events"]) ? raw["events"] : [];
    const events: RevocationEvent[] = [];
    for (const item of rawEvents) {
      if (isRecord(item)) {
        events.push(item as unknown as RevocationEvent);
      }
    }
    return { epoch, latestEventId, hasMore: raw["hasMore"] === true, events };
  };

  let batch = await fetchBatch(cursor);
  if (
    cursor > 0 &&
    ((storedEpoch.length > 0 && batch.epoch.length > 0 && batch.epoch !== storedEpoch) ||
      batch.latestEventId < cursor)
  ) {
    cursor = 0;
    batch = await fetchBatch(0);
  }

  let ingested = 0;
  let nextEpoch = batch.epoch.length > 0 ? batch.epoch : storedEpoch;
  const writeMeta = async (syncedAt: number | null): Promise<void> => {
    await env.DB.prepare(
      "INSERT INTO revocation_sync_meta (id, epoch, last_event_id, last_synced_at, updated_at) " +
        "VALUES (1, ?, ?, ?, ?) " +
        "ON CONFLICT(id) DO UPDATE SET epoch = excluded.epoch, last_event_id = excluded.last_event_id, last_synced_at = excluded.last_synced_at, updated_at = excluded.updated_at",
    )
      .bind(nextEpoch, cursor, syncedAt, nowSec)
      .run();
  };

  for (let page = 1; ; page += 1) {
    if (page > MAX_FEED_PAGES_PER_SYNC) {
      throw new BridgeError(
        503,
        "revocation_sync_incomplete",
        "Revocation feed backlog was not fully drained",
      );
    }
    // A later page from another generation (new epoch, or a log restarted below the cursor)
    // restarts the drain from zero before any cursor of the new generation is stored.
    if (
      page > 1 &&
      ((batch.epoch.length > 0 && batch.epoch !== nextEpoch) || batch.latestEventId < cursor)
    ) {
      cursor = 0;
      nextEpoch = batch.epoch.length > 0 ? batch.epoch : nextEpoch;
      await writeMeta(null);
      batch = await fetchBatch(0);
      continue;
    }
    // A backlog is known as soon as a page says hasMore: clear freshness first, so the gate fails
    // closed until the final page is in, whatever happens to the later pages.
    if (batch.hasMore) {
      await writeMeta(null);
    }

    const orderedEvents = [...batch.events].sort(
      (a, b) =>
        (typeof a.eventId === "number" ? a.eventId : 0) -
        (typeof b.eventId === "number" ? b.eventId : 0),
    );

    let maxProcessedEventId = 0;
    for (const ev of orderedEvents) {
      const evId =
        typeof ev.eventId === "number" && Number.isInteger(ev.eventId) && ev.eventId > 0
          ? ev.eventId
          : 0;
      const expiresAt = parseTimestampSec(ev.expiresAt);
      if (expiresAt === null || expiresAt <= nowSec) {
        // The bridge was behind for longer than the event lived. Its entitlements are over, its stored data is not.
        const deletedAccount =
          ev.reason === ACCOUNT_DELETED_REASON && typeof ev.sub === "string" ? ev.sub.trim() : "";
        if (deletedAccount.length > 0) {
          // The cursor moves past this event for good, so one without a usable expiry erases what exists now.
          await env.DB.batch(prepareAccountPurge(env.DB, deletedAccount, expiresAt ?? nowSec));
        }
        if (evId > maxProcessedEventId) {
          maxProcessedEventId = evId;
        }
        continue;
      }
      const stored = await ingestRevocationEvent(env.DB, ev, nowSec);
      ingested += 1;
      if (stored.eventId > maxProcessedEventId) {
        maxProcessedEventId = stored.eventId;
      }
      await fanOutRevocation(env, stored, nowSec);
    }

    cursor =
      maxProcessedEventId > 0
        ? Math.max(cursor, maxProcessedEventId)
        : Math.max(cursor, batch.latestEventId);
    nextEpoch = batch.epoch.length > 0 ? batch.epoch : nextEpoch;

    if (!batch.hasMore) {
      await writeMeta(nowSec);
      return { ingested, cursor, epoch: nextEpoch };
    }
    await writeMeta(null);
    if (maxProcessedEventId === 0) {
      throw new BridgeError(
        503,
        "revocation_sync_incomplete",
        "Revocation feed reported more events but returned none",
      );
    }
    batch = await fetchBatch(cursor);
  }
}

export async function handleRevocationSyncRequest(
  request: Request,
  env: Env,
  runtime: RevocationRuntime,
): Promise<Response> {
  const cfg = requireRevocationConfig(env);
  verifyRevocationControlBearer(request, cfg.pushSecret);
  const synced = await syncRevocationFeed(env, runtime);
  const retried = await retryPendingTerminations(env, runtime.nowSec());
  return jsonResponse({ ok: true, ...synced, ...retried });
}

export async function registerHostSessionWithFence(
  db: D1Database,
  sessionId: string,
  identity: VerifiedHostIdentity,
  nowSec: number,
): Promise<{ readonly admitted: boolean; readonly reason?: string }> {
  if (await isIdentityRevoked(db, identity, nowSec)) {
    return { admitted: false, reason: "entitlement_revoked" };
  }

  await db
    .prepare(
      "INSERT INTO active_host_sessions (session_id, node_id, account_id, jti, connected_at, expires_at) " +
        "VALUES (?, ?, ?, ?, ?, ?) " +
        "ON CONFLICT(session_id) DO UPDATE SET node_id = excluded.node_id, account_id = excluded.account_id, jti = excluded.jti, connected_at = excluded.connected_at, expires_at = excluded.expires_at",
    )
    .bind(sessionId, identity.nodeId, identity.accountId, identity.jti, nowSec, identity.exp)
    .run();

  const revokedAfterWrite = await isIdentityRevoked(db, identity, nowSec);
  const pendingRows = await db
    .prepare(
      "SELECT r.jti, r.sub, r.node_id, r.revoked_at, r.expires_at, r.reason FROM pending_terminations pt " +
        "INNER JOIN revocations r ON r.revocation_id = pt.revocation_id " +
        "WHERE pt.node_id = ? AND r.expires_at > ?",
    )
    .bind(identity.nodeId, nowSec)
    .all<RevocationMatchRow>();
  const hasMatchingPending = pendingRows.results.some((row) =>
    revocationMatchesIdentity(row, identity, nowSec),
  );

  if (revokedAfterWrite || hasMatchingPending) {
    await db
      .prepare("DELETE FROM active_host_sessions WHERE session_id = ?")
      .bind(sessionId)
      .run();
    return { admitted: false, reason: "entitlement_revoked" };
  }

  return { admitted: true };
}
