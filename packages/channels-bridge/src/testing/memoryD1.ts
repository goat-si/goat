import type { D1Database, D1PreparedStatement, D1Result } from "../types.ts";

interface ChannelBindingRecord {
  platform: string;
  external_scope_id: string;
  account_id: string;
  host_node_id: string;
  connection_id: string;
  status: string;
  version: number;
  bound_at: number;
  updated_at: number;
}

interface SpentNonceRecord {
  nonce: string;
  purpose: string;
  expires_at: number;
  spent_at: number;
}

interface PendingOAuthRecord {
  handoff_code: string;
  kind: string;
  platform: string;
  account_id: string;
  host_node_id: string;
  connection_id: string;
  host_state_hash: string;
  external_scope_id: string;
  payload_json: string;
  expires_at: number;
  created_at: number;
}

interface PendingDeepLinkRecord {
  nonce: string;
  platform: string;
  account_id: string;
  host_node_id: string;
  connection_id: string;
  bot_id: string;
  expires_at: number;
  created_at: number;
}

interface TelegramBoundHandoffRecord {
  handoff_code: string;
  nonce: string;
  account_id: string;
  host_node_id: string;
  connection_id: string;
  bot_id: string;
  chat_id: string;
  telegram_user_id: string;
  chat_title: string;
  bot_username: string;
  binding_version: number;
  bound_at: number;
  expires_at: number;
}

interface RevocationRecord {
  revocation_id: string;
  event_id: number;
  epoch: string;
  jti: string;
  sub: string;
  node_id: string;
  revoked_at: number;
  expires_at: number;
  reason: string;
}

interface SyncMetaRecord {
  id: number;
  epoch: string;
  last_event_id: number;
  last_synced_at: number | null;
  updated_at: number;
}

interface ActiveSessionRecord {
  session_id: string;
  node_id: string;
  account_id: string;
  jti: string;
  connected_at: number;
  expires_at: number;
}

interface PendingTerminationRecord {
  node_id: string;
  revocation_id: string;
  attempts: number;
  created_at: number;
}

interface DiscordChannelGuildRecord {
  channel_id: string;
  guild_id: string;
  channel_type: number;
  verified_at: number;
}

interface WebhookDedupRecord {
  dedup_key: string;
  platform: string;
  expires_at: number;
}

interface PendingWebhookDeliveryRecord {
  delivery_id: string;
  node_id: string;
  platform: string;
  payload_json: string;
  created_at: number;
  expires_at: number;
  account_id: string;
  seq: number;
}

export class MemoryD1Database implements D1Database {
  readonly channelBindings = new Map<string, ChannelBindingRecord>();
  readonly spentNonces = new Map<string, SpentNonceRecord>();
  readonly pendingOAuth = new Map<string, PendingOAuthRecord>();
  readonly pendingDeepLinks = new Map<string, PendingDeepLinkRecord>();
  readonly telegramBoundHandoffs = new Map<string, TelegramBoundHandoffRecord>();
  readonly revocations = new Map<string, RevocationRecord>();
  syncMeta: SyncMetaRecord | null = null;
  readonly activeSessions = new Map<string, ActiveSessionRecord>();
  readonly pendingTerminations = new Map<string, PendingTerminationRecord>();
  readonly discordChannelGuilds = new Map<string, DiscordChannelGuildRecord>();
  readonly webhookDedup = new Map<string, WebhookDedupRecord>();
  readonly pendingWebhookDeliveries = new Map<string, PendingWebhookDeliveryRecord>();
  private deliverySeq = 0;
  private batchLock: Promise<void> = Promise.resolve();

  failNextQuery = false;
  failQueryPredicate: ((sql: string) => boolean) | undefined = undefined;
  onAfterSessionUpsert: (() => Promise<void>) | undefined = undefined;
  onBatchExecuted: ((sqls: readonly string[]) => void) | undefined = undefined;

  prepare(query: string): D1PreparedStatement {
    return new MemoryD1Statement(this, query, []);
  }

  private cloneMap<V extends object>(m: Map<string, V>): Map<string, V> {
    const out = new Map<string, V>();
    for (const [k, v] of m.entries()) {
      out.set(k, { ...v });
    }
    return out;
  }

  private restoreMap<V extends object>(target: Map<string, V>, snap: Map<string, V>): void {
    target.clear();
    for (const [k, v] of snap.entries()) {
      target.set(k, v);
    }
  }

  async batch<T = Record<string, unknown>>(
    statements: readonly D1PreparedStatement[],
  ): Promise<readonly D1Result<T>[]> {
    // Serialize batches like SQLite/D1 transactions so concurrent batch() calls never interleave or clobber rollbacks.
    const prev = this.batchLock;
    let releaseLock: () => void = () => undefined;
    this.batchLock = new Promise<void>((resolve) => {
      releaseLock = resolve;
    });
    await prev;
    try {
      return await this.runAtomicBatch<T>(statements);
    } finally {
      releaseLock();
    }
  }

  private async runAtomicBatch<T = Record<string, unknown>>(
    statements: readonly D1PreparedStatement[],
  ): Promise<readonly D1Result<T>[]> {
    // True SQLite/D1 atomic transaction semantics: snapshot state before batch and roll back on any failure.
    const snap = {
      channelBindings: this.cloneMap(this.channelBindings),
      spentNonces: this.cloneMap(this.spentNonces),
      pendingOAuth: this.cloneMap(this.pendingOAuth),
      pendingDeepLinks: this.cloneMap(this.pendingDeepLinks),
      telegramBoundHandoffs: this.cloneMap(this.telegramBoundHandoffs),
      revocations: this.cloneMap(this.revocations),
      syncMeta: this.syncMeta !== null ? { ...this.syncMeta } : null,
      activeSessions: this.cloneMap(this.activeSessions),
      pendingTerminations: this.cloneMap(this.pendingTerminations),
      discordChannelGuilds: this.cloneMap(this.discordChannelGuilds),
      webhookDedup: this.cloneMap(this.webhookDedup),
      pendingWebhookDeliveries: this.cloneMap(this.pendingWebhookDeliveries),
      deliverySeq: this.deliverySeq,
    };
    const out: D1Result<T>[] = [];
    const sqls: string[] = [];
    try {
      for (const stmt of statements) {
        if (stmt instanceof MemoryD1Statement) {
          sqls.push(stmt.rawSql());
        }
        out.push(await stmt.all<T>());
      }
      if (this.onBatchExecuted !== undefined) {
        this.onBatchExecuted(sqls);
      }
      return out;
    } catch (err) {
      this.restoreMap(this.channelBindings, snap.channelBindings);
      this.restoreMap(this.spentNonces, snap.spentNonces);
      this.restoreMap(this.pendingOAuth, snap.pendingOAuth);
      this.restoreMap(this.pendingDeepLinks, snap.pendingDeepLinks);
      this.restoreMap(this.telegramBoundHandoffs, snap.telegramBoundHandoffs);
      this.restoreMap(this.revocations, snap.revocations);
      this.syncMeta = snap.syncMeta;
      this.restoreMap(this.activeSessions, snap.activeSessions);
      this.restoreMap(this.pendingTerminations, snap.pendingTerminations);
      this.restoreMap(this.discordChannelGuilds, snap.discordChannelGuilds);
      this.restoreMap(this.webhookDedup, snap.webhookDedup);
      this.restoreMap(this.pendingWebhookDeliveries, snap.pendingWebhookDeliveries);
      this.deliverySeq = snap.deliverySeq;
      throw err;
    }
  }

  async execute(
    rawSql: string,
    params: readonly unknown[],
  ): Promise<{ rows: Record<string, unknown>[]; changes: number }> {
    if (this.failNextQuery) {
      this.failNextQuery = false;
      throw new Error("Simulated D1 failure");
    }
    const sql = rawSql.replace(/\s+/g, " ").trim();
    if (this.failQueryPredicate !== undefined && this.failQueryPredicate(sql)) {
      throw new Error(`Simulated D1 failure for SQL: ${sql}`);
    }

    if (sql.startsWith("SELECT last_synced_at FROM revocation_sync_meta")) {
      return {
        rows: this.syncMeta !== null ? [{ last_synced_at: this.syncMeta.last_synced_at }] : [],
        changes: 0,
      };
    }
    if (sql.startsWith("SELECT epoch, last_event_id, last_synced_at FROM revocation_sync_meta")) {
      return {
        rows: this.syncMeta !== null ? [{ ...this.syncMeta }] : [],
        changes: 0,
      };
    }
    if (sql.startsWith("INSERT INTO revocation_sync_meta (id, epoch, last_event_id, last_synced_at, updated_at) VALUES (1, ?, ?, ?, ?)")) {
      const epoch = String(params[0] ?? "");
      const lastEventId = Number(params[1] ?? 0);
      const lastSyncedAt = params[2] === null ? null : Number(params[2]);
      const updatedAt = Number(params[3] ?? 0);
      this.syncMeta = { id: 1, epoch, last_event_id: lastEventId, last_synced_at: lastSyncedAt, updated_at: updatedAt };
      return { rows: [], changes: 1 };
    }

    if (sql.startsWith("SELECT jti, sub, node_id, revoked_at, expires_at, reason FROM revocations")) {
      const nowSec = Number(params[0]);
      const jti = String(params[1] ?? "");
      const sub = String(params[2] ?? "");
      const nodeId = String(params[3] ?? "");
      const rows: Record<string, unknown>[] = [];
      for (const rec of this.revocations.values()) {
        if (rec.expires_at <= nowSec) continue;
        const match =
          (rec.jti.length > 0 && rec.jti === jti) ||
          (rec.sub.length > 0 && rec.sub === sub) ||
          (rec.node_id.length > 0 && rec.node_id === nodeId);
        if (match) {
          rows.push({
            jti: rec.jti,
            sub: rec.sub,
            node_id: rec.node_id,
            revoked_at: rec.revoked_at,
            expires_at: rec.expires_at,
            reason: rec.reason,
          });
        }
      }
      return { rows, changes: 0 };
    }
    if (sql.startsWith("SELECT revocation_id FROM revocations WHERE sub = ? AND reason = 'account_deleted'")) {
      const rows = [...this.revocations.values()]
        .filter((rec) => rec.sub === String(params[0]) && rec.reason === "account_deleted")
        .map((rec) => ({ revocation_id: rec.revocation_id }));
      return { rows, changes: 0 };
    }
    if (sql.startsWith("INSERT INTO revocations ")) {
      const revocationId = String(params[0]);
      const existing = this.revocations.get(revocationId);
      const next: RevocationRecord = {
        revocation_id: revocationId,
        event_id: Number(params[1]),
        epoch: String(params[2]),
        jti: String(params[3]),
        sub: String(params[4]),
        node_id: String(params[5]),
        revoked_at: existing !== undefined ? Math.max(existing.revoked_at, Number(params[6])) : Number(params[6]),
        expires_at: existing !== undefined ? Math.max(existing.expires_at, Number(params[7])) : Number(params[7]),
        reason: String(params[8]),
      };
      this.revocations.set(revocationId, next);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("DELETE FROM revocations WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.revocations, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO active_host_sessions ")) {
      const rec: ActiveSessionRecord = {
        session_id: String(params[0]),
        node_id: String(params[1]),
        account_id: String(params[2]),
        jti: String(params[3]),
        connected_at: Number(params[4]),
        expires_at: Number(params[5]),
      };
      this.activeSessions.set(rec.session_id, rec);
      if (this.onAfterSessionUpsert !== undefined) {
        const hook = this.onAfterSessionUpsert;
        this.onAfterSessionUpsert = undefined;
        await hook();
      }
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT session_id, node_id FROM active_host_sessions")) {
      const nodeId = String(params[0] ?? "");
      const sub = String(params[2] ?? "");
      const jti = String(params[4] ?? "");
      const rows: Record<string, unknown>[] = [];
      for (const sess of this.activeSessions.values()) {
        if (
          (nodeId.length > 0 && sess.node_id === nodeId) ||
          (sub.length > 0 && sess.account_id === sub) ||
          (jti.length > 0 && sess.jti === jti)
        ) {
          rows.push({ session_id: sess.session_id, node_id: sess.node_id });
        }
      }
      return { rows, changes: 0 };
    }
    if (sql.startsWith("DELETE FROM active_host_sessions WHERE session_id = ?")) {
      return { rows: [], changes: this.activeSessions.delete(String(params[0])) ? 1 : 0 };
    }
    if (sql.startsWith("DELETE FROM active_host_sessions WHERE node_id = ?")) {
      const nodeId = String(params[0]);
      let changes = 0;
      for (const [sid, sess] of this.activeSessions.entries()) {
        if (sess.node_id === nodeId) {
          this.activeSessions.delete(sid);
          changes += 1;
        }
      }
      return { rows: [], changes };
    }
    if (sql.startsWith("DELETE FROM active_host_sessions WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.activeSessions, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO pending_terminations ")) {
      const nodeId = String(params[0]);
      const revocationId = String(params[1]);
      const key = `${nodeId}\u0000${revocationId}`;
      if (this.pendingTerminations.has(key)) return { rows: [], changes: 0 };
      this.pendingTerminations.set(key, {
        node_id: nodeId,
        revocation_id: revocationId,
        attempts: 0,
        created_at: Number(params[2]),
      });
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("DELETE FROM pending_terminations WHERE node_id = ? AND revocation_id = ?")) {
      const key = `${String(params[0])}\u0000${String(params[1])}`;
      return { rows: [], changes: this.pendingTerminations.delete(key) ? 1 : 0 };
    }
    if (sql.startsWith("UPDATE pending_terminations SET attempts = attempts + 1")) {
      const key = `${String(params[0])}\u0000${String(params[1])}`;
      const rec = this.pendingTerminations.get(key);
      if (rec !== undefined) {
        rec.attempts += 1;
        return { rows: [], changes: 1 };
      }
      return { rows: [], changes: 0 };
    }
    if (sql.startsWith("SELECT pt.node_id, pt.revocation_id, r.event_id")) {
      const rows: Record<string, unknown>[] = [];
      for (const pt of this.pendingTerminations.values()) {
        const rev = this.revocations.get(pt.revocation_id);
        if (rev === undefined) continue;
        rows.push({
          node_id: pt.node_id,
          revocation_id: pt.revocation_id,
          event_id: rev.event_id,
          epoch: rev.epoch,
          jti: rev.jti,
          sub: rev.sub,
          target_node_id: rev.node_id,
          revoked_at: rev.revoked_at,
          expires_at: rev.expires_at,
          reason: rev.reason,
        });
      }
      return { rows, changes: 0 };
    }
    if (sql.startsWith("SELECT r.jti, r.sub, r.node_id, r.revoked_at, r.expires_at, r.reason FROM pending_terminations")) {
      const nodeId = String(params[0]);
      const nowSec = Number(params[1]);
      const rows: Record<string, unknown>[] = [];
      for (const pt of this.pendingTerminations.values()) {
        if (pt.node_id !== nodeId) continue;
        const rev = this.revocations.get(pt.revocation_id);
        if (rev === undefined || rev.expires_at <= nowSec) continue;
        rows.push({ jti: rev.jti, sub: rev.sub, node_id: rev.node_id, revoked_at: rev.revoked_at, expires_at: rev.expires_at, reason: rev.reason });
      }
      return { rows, changes: 0 };
    }
    if (sql.startsWith("SELECT pt.revocation_id, r.jti, r.sub, r.node_id, r.revoked_at, r.reason FROM pending_terminations")) {
      const nodeId = String(params[0]);
      const nowSec = Number(params[1]);
      const rows: Record<string, unknown>[] = [];
      for (const pt of this.pendingTerminations.values()) {
        if (pt.node_id !== nodeId) continue;
        const rev = this.revocations.get(pt.revocation_id);
        if (rev === undefined || rev.expires_at <= nowSec) continue;
        rows.push({ revocation_id: pt.revocation_id, jti: rev.jti, sub: rev.sub, node_id: rev.node_id, revoked_at: rev.revoked_at, reason: rev.reason });
      }
      return { rows, changes: 0 };
    }

    if (sql.startsWith("INSERT INTO spent_nonces ")) {
      const nonce = String(params[0]);
      if (this.spentNonces.has(nonce)) {
        if (!sql.includes("ON CONFLICT")) {
          throw new Error("UNIQUE constraint failed: spent_nonces.nonce");
        }
        return { rows: [], changes: 0 };
      }
      this.spentNonces.set(nonce, {
        nonce,
        purpose: String(params[1]),
        expires_at: Number(params[2]),
        spent_at: Number(params[3]),
      });
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT nonce FROM spent_nonces WHERE nonce = ?")) {
      const rec = this.spentNonces.get(String(params[0]));
      return { rows: rec !== undefined ? [{ nonce: rec.nonce }] : [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM spent_nonces WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.spentNonces, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO channel_bindings ")) {
      const isLiteralTelegram = sql.includes("VALUES ('telegram'");
      const platform = isLiteralTelegram ? "telegram" : String(params[0]);
      const scopeId = isLiteralTelegram ? String(params[0]) : String(params[1]);
      const offset = isLiteralTelegram ? 1 : 2;
      const key = `${platform}\u0000${scopeId}`;
      if (this.channelBindings.has(key)) {
        if (!sql.includes("ON CONFLICT")) {
          throw new Error("UNIQUE constraint failed: channel_bindings.platform, channel_bindings.external_scope_id");
        }
        return { rows: [], changes: 0 };
      }
      this.channelBindings.set(key, {
        platform,
        external_scope_id: scopeId,
        account_id: String(params[offset]),
        host_node_id: String(params[offset + 1]),
        connection_id: String(params[offset + 2]),
        status: "active",
        version: 1,
        bound_at: Number(params[offset + 3]),
        updated_at: Number(params[offset + 4]),
      });
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("UPDATE channel_bindings SET account_id = ?, host_node_id = ?") && sql.includes("AND version = ?")) {
      const key = `telegram\u0000${String(params[4])}`;
      const rec = this.channelBindings.get(key);
      const expectedVersion = Number(params[5]);
      const accountId = String(params[6]);
      if (
        rec === undefined ||
        rec.version !== expectedVersion ||
        (rec.account_id !== accountId && rec.status === "active")
      ) {
        return { rows: [], changes: 0 };
      }
      rec.account_id = String(params[0]);
      rec.host_node_id = String(params[1]);
      rec.connection_id = String(params[2]);
      rec.status = "active";
      rec.version += 1;
      rec.updated_at = Number(params[3]);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("UPDATE channel_bindings SET account_id = ?, host_node_id = ?")) {
      const key = `${String(params[4])}\u0000${String(params[5])}`;
      const rec = this.channelBindings.get(key);
      if (rec === undefined || (rec.account_id !== String(params[6]) && rec.status === "active")) {
        return { rows: [], changes: 0 };
      }
      rec.account_id = String(params[0]);
      rec.host_node_id = String(params[1]);
      rec.connection_id = String(params[2]);
      rec.status = "active";
      rec.version += 1;
      rec.updated_at = Number(params[3]);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? WHERE platform = 'discord' AND account_id = ?")) {
      const updatedAt = Number(params[0]);
      const accountId = String(params[1]);
      const hostNodeId = String(params[2]);
      const connectionId = String(params[3]);
      const hasRemainingGuild = [...this.channelBindings.values()].some(
        (b) =>
          b.platform === "discord" &&
          b.account_id === accountId &&
          b.host_node_id === hostNodeId &&
          b.connection_id === connectionId &&
          !b.external_scope_id.startsWith("user:") &&
          b.status === "active",
      );
      if (hasRemainingGuild) {
        return { rows: [], changes: 0 };
      }
      let changes = 0;
      for (const rec of this.channelBindings.values()) {
        if (
          rec.platform === "discord" &&
          rec.account_id === accountId &&
          rec.host_node_id === hostNodeId &&
          rec.connection_id === connectionId &&
          rec.external_scope_id.startsWith("user:") &&
          rec.status === "active"
        ) {
          rec.status = "revoked";
          rec.version += 1;
          rec.updated_at = updatedAt;
          changes += 1;
        }
      }
      return { rows: [], changes };
    }
    if (sql.startsWith("UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? WHERE platform = ? AND external_scope_id = ? AND account_id = ?")) {
      const key = `${String(params[1])}\u0000${String(params[2])}`;
      const rec = this.channelBindings.get(key);
      if (rec === undefined || rec.status !== "active" || rec.account_id !== String(params[3]) || rec.host_node_id !== String(params[4])) {
        return { rows: [], changes: 0 };
      }
      rec.status = "revoked";
      rec.version += 1;
      rec.updated_at = Number(params[0]);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("UPDATE channel_bindings SET status = 'revoked', version = version + 1, updated_at = ? WHERE platform = 'slack'")) {
      const rec = this.channelBindings.get(`slack\u0000${String(params[1])}`);
      if (rec === undefined || rec.status !== "active") return { rows: [], changes: 0 };
      rec.status = "revoked";
      rec.version += 1;
      rec.updated_at = Number(params[0]);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT version FROM channel_bindings WHERE platform = ? AND external_scope_id = ?")) {
      const rec = this.channelBindings.get(`${String(params[0])}\u0000${String(params[1])}`);
      return { rows: rec !== undefined ? [{ version: rec.version }] : [], changes: 0 };
    }
    if (sql.startsWith("SELECT platform, external_scope_id, account_id")) {
      const rec = this.channelBindings.get(`${String(params[0])}\u0000${String(params[1])}`);
      const requireActive = sql.includes("AND status = 'active'");
      return {
        rows: rec !== undefined && (!requireActive || rec.status === "active") ? [{ ...rec }] : [],
        changes: 0,
      };
    }
    if (sql.startsWith("SELECT external_scope_id FROM channel_bindings")) {
      const rec = this.channelBindings.get(`${String(params[0])}\u0000${String(params[1])}`);
      const ok =
        rec !== undefined &&
        rec.status === "active" &&
        rec.account_id === String(params[2]) &&
        rec.host_node_id === String(params[3]);
      return { rows: ok ? [{ external_scope_id: rec.external_scope_id }] : [], changes: 0 };
    }

    if (sql.startsWith("INSERT INTO pending_oauth ")) {
      const isPkce = sql.includes("'pkce'");
      const platform = sql.includes("'slack'") ? "slack" : "discord";
      const rec: PendingOAuthRecord = isPkce
        ? {
            handoff_code: String(params[0]),
            kind: "pkce",
            platform,
            account_id: String(params[1]),
            host_node_id: String(params[2]),
            connection_id: String(params[3]),
            host_state_hash: String(params[4]),
            external_scope_id: "",
            payload_json: String(params[5]),
            expires_at: Number(params[6]),
            created_at: Number(params[7]),
          }
        : {
            handoff_code: String(params[0]),
            kind: "handoff",
            platform,
            account_id: String(params[1]),
            host_node_id: String(params[2]),
            connection_id: String(params[3]),
            host_state_hash: String(params[4]),
            external_scope_id: String(params[5]),
            payload_json: String(params[6]),
            expires_at: Number(params[7]),
            created_at: Number(params[8]),
          };
      this.pendingOAuth.set(rec.handoff_code, rec);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT payload_json FROM pending_oauth WHERE handoff_code = ? AND kind = 'pkce'")) {
      const rec = this.pendingOAuth.get(String(params[0]));
      return { rows: rec !== undefined && rec.kind === "pkce" && rec.expires_at > Number(params[1]) ? [{ payload_json: rec.payload_json }] : [], changes: 0 };
    }
    if (sql.startsWith("SELECT handoff_code, platform, account_id, host_node_id, host_state_hash, payload_json, expires_at FROM pending_oauth")) {
      const rec = this.pendingOAuth.get(String(params[0]));
      return { rows: rec !== undefined && rec.kind === "handoff" ? [{ ...rec }] : [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM pending_oauth WHERE handoff_code = ? AND kind = 'handoff'")) {
      const rec = this.pendingOAuth.get(String(params[0]));
      if (rec !== undefined && rec.kind === "handoff" && rec.account_id === String(params[1]) && rec.host_node_id === String(params[2])) {
        this.pendingOAuth.delete(rec.handoff_code);
        return { rows: [], changes: 1 };
      }
      return { rows: [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM pending_oauth WHERE handoff_code = ?")) {
      return { rows: [], changes: this.pendingOAuth.delete(String(params[0])) ? 1 : 0 };
    }
    if (sql.startsWith("DELETE FROM pending_oauth WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.pendingOAuth, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO pending_deeplinks ")) {
      const rec: PendingDeepLinkRecord = {
        nonce: String(params[0]),
        platform: "telegram",
        account_id: String(params[1]),
        host_node_id: String(params[2]),
        connection_id: String(params[3]),
        bot_id: String(params[4]),
        expires_at: Number(params[5]),
        created_at: Number(params[6]),
      };
      this.pendingDeepLinks.set(rec.nonce, rec);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT nonce, account_id, host_node_id, connection_id, bot_id, expires_at FROM pending_deeplinks")) {
      const rec = this.pendingDeepLinks.get(String(params[0]));
      return { rows: rec !== undefined && rec.expires_at > Number(params[1]) ? [{ ...rec }] : [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM pending_deeplinks WHERE nonce = ?")) {
      return { rows: [], changes: this.pendingDeepLinks.delete(String(params[0])) ? 1 : 0 };
    }
    if (sql.startsWith("DELETE FROM pending_deeplinks WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.pendingDeepLinks, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO telegram_bound_handoffs ")) {
      let chatId: string;
      let tailOffset: number;
      if (sql.includes("SELECT external_scope_id FROM channel_bindings")) {
        const subChatId = String(params[6]);
        const subAccount = String(params[7]);
        const subNode = String(params[8]);
        const subVersion = Number(params[9]);
        const bound = this.channelBindings.get(`telegram\u0000${subChatId}`);
        if (
          bound === undefined ||
          bound.status !== "active" ||
          bound.account_id !== subAccount ||
          bound.host_node_id !== subNode ||
          bound.version !== subVersion
        ) {
          throw new Error("NOT NULL constraint failed: telegram_bound_handoffs.chat_id");
        }
        chatId = bound.external_scope_id;
        tailOffset = 10;
      } else {
        chatId = String(params[6]);
        tailOffset = 7;
      }
      const rec: TelegramBoundHandoffRecord = {
        handoff_code: String(params[0]),
        nonce: String(params[1]),
        account_id: String(params[2]),
        host_node_id: String(params[3]),
        connection_id: String(params[4]),
        bot_id: String(params[5]),
        chat_id: chatId,
        telegram_user_id: String(params[tailOffset]),
        chat_title: String(params[tailOffset + 1]),
        bot_username: String(params[tailOffset + 2]),
        binding_version: Number(params[tailOffset + 3]),
        bound_at: Number(params[tailOffset + 4]),
        expires_at: Number(params[tailOffset + 5]),
      };
      this.telegramBoundHandoffs.set(rec.handoff_code, rec);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT handoff_code, nonce, account_id, host_node_id, connection_id, bot_id, chat_id, telegram_user_id, chat_title, bot_username, binding_version, bound_at, expires_at FROM telegram_bound_handoffs")) {
      const rec = this.telegramBoundHandoffs.get(String(params[0]));
      return { rows: rec !== undefined ? [{ ...rec }] : [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM telegram_bound_handoffs WHERE handoff_code = ? AND account_id = ? AND host_node_id = ?")) {
      const rec = this.telegramBoundHandoffs.get(String(params[0]));
      if (rec !== undefined && rec.account_id === String(params[1]) && rec.host_node_id === String(params[2])) {
        this.telegramBoundHandoffs.delete(rec.handoff_code);
        return { rows: [], changes: 1 };
      }
      return { rows: [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM telegram_bound_handoffs WHERE handoff_code = ?")) {
      return { rows: [], changes: this.telegramBoundHandoffs.delete(String(params[0])) ? 1 : 0 };
    }
    if (sql.startsWith("DELETE FROM telegram_bound_handoffs WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.telegramBoundHandoffs, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO discord_channel_guilds ")) {
      this.discordChannelGuilds.set(String(params[0]), {
        channel_id: String(params[0]),
        guild_id: String(params[1]),
        channel_type: Number(params[2]),
        verified_at: Number(params[3]),
      });
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT guild_id FROM discord_channel_guilds WHERE channel_id = ?")) {
      const rec = this.discordChannelGuilds.get(String(params[0]));
      return { rows: rec !== undefined ? [{ guild_id: rec.guild_id }] : [], changes: 0 };
    }

    if (sql.startsWith("SELECT dedup_key FROM webhook_dedup WHERE dedup_key = ?")) {
      const rec = this.webhookDedup.get(String(params[0]));
      return { rows: rec !== undefined ? [{ dedup_key: rec.dedup_key }] : [], changes: 0 };
    }
    if (sql.startsWith("INSERT INTO webhook_dedup ")) {
      const key = String(params[0]);
      if (this.webhookDedup.has(key)) {
        if (!sql.includes("ON CONFLICT")) {
          throw new Error("UNIQUE constraint failed: webhook_dedup.dedup_key");
        }
        return { rows: [], changes: 0 };
      }
      this.webhookDedup.set(key, { dedup_key: key, platform: String(params[1]), expires_at: Number(params[2]) });
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("DELETE FROM webhook_dedup WHERE dedup_key = ?")) {
      return {
        rows: [],
        changes: this.webhookDedup.delete(String(params[0])) ? 1 : 0,
      };
    }
    if (sql.startsWith("DELETE FROM webhook_dedup WHERE expires_at <= ?")) {
      return { rows: [], changes: this.pruneByExpiry(this.webhookDedup, Number(params[0])) };
    }

    if (sql.startsWith("INSERT INTO pending_webhook_deliveries ")) {
      const owner = this.channelBindings.get(`${String(params[6])}\u0000${String(params[7])}`)?.account_id;
      if (owner !== String(params[8])) {
        throw new Error("NOT NULL constraint failed: pending_webhook_deliveries.account_id");
      }
      this.deliverySeq += 1;
      const rec: PendingWebhookDeliveryRecord = {
        delivery_id: String(params[0]),
        node_id: String(params[1]),
        platform: String(params[2]),
        payload_json: String(params[3]),
        created_at: Number(params[4]),
        expires_at: Number(params[5]),
        account_id: owner,
        seq: this.deliverySeq,
      };
      this.pendingWebhookDeliveries.set(rec.delivery_id, rec);
      return { rows: [], changes: 1 };
    }
    if (sql.startsWith("SELECT delivery_id, payload_json FROM pending_webhook_deliveries")) {
      const nodeId = String(params[0]);
      const nowSec = Number(params[1]);
      const matching = [...this.pendingWebhookDeliveries.values()]
        .filter((rec) => rec.node_id === nodeId && rec.expires_at > nowSec)
        .sort((a, b) => (a.created_at !== b.created_at ? a.created_at - b.created_at : a.seq - b.seq));
      return {
        rows: matching.map((rec) => ({
          delivery_id: rec.delivery_id,
          payload_json: rec.payload_json,
        })),
        changes: 0,
      };
    }
    if (sql.startsWith("DELETE FROM pending_webhook_deliveries WHERE delivery_id = ? AND node_id = ?")) {
      const deliveryId = String(params[0]);
      const nodeId = String(params[1]);
      const rec = this.pendingWebhookDeliveries.get(deliveryId);
      if (rec !== undefined && rec.node_id === nodeId) {
        this.pendingWebhookDeliveries.delete(deliveryId);
        return { rows: [], changes: 1 };
      }
      return { rows: [], changes: 0 };
    }
    if (sql.startsWith("DELETE FROM pending_webhook_deliveries WHERE delivery_id = ?")) {
      return {
        rows: [],
        changes: this.pendingWebhookDeliveries.delete(String(params[0])) ? 1 : 0,
      };
    }
    if (sql.startsWith("DELETE FROM pending_webhook_deliveries WHERE expires_at <= ?")) {
      return {
        rows: [],
        changes: this.pruneByExpiry(this.pendingWebhookDeliveries, Number(params[0])),
      };
    }

    throw new Error(`MemoryD1Database: unsupported SQL: ${sql}`);
  }

  private pruneByExpiry(map: Map<string, { expires_at: number }>, nowSec: number): number {
    let changes = 0;
    for (const [k, v] of map.entries()) {
      if (v.expires_at <= nowSec) {
        map.delete(k);
        changes += 1;
      }
    }
    return changes;
  }
}

class MemoryD1Statement implements D1PreparedStatement {
  private readonly db: MemoryD1Database;
  private readonly query: string;
  private readonly params: readonly unknown[];

  constructor(db: MemoryD1Database, query: string, params: readonly unknown[]) {
    this.db = db;
    this.query = query;
    this.params = params;
  }

  bind(...values: readonly unknown[]): D1PreparedStatement {
    return new MemoryD1Statement(this.db, this.query, values);
  }

  rawSql(): string {
    return this.query;
  }

  async first<T = Record<string, unknown>>(colName?: string): Promise<T | null> {
    const res = await this.db.execute(this.query, this.params);
    const row = res.rows[0];
    if (row === undefined) return null;
    if (colName !== undefined) return (row[colName] as T | undefined) ?? null;
    return row as T;
  }

  async run(): Promise<D1Result<Record<string, unknown>>> {
    const res = await this.db.execute(this.query, this.params);
    return { results: res.rows, success: true, meta: { changes: res.changes } };
  }

  async all<T = Record<string, unknown>>(): Promise<D1Result<T>> {
    const res = await this.db.execute(this.query, this.params);
    return { results: res.rows as T[], success: true, meta: { changes: res.changes } };
  }
}
