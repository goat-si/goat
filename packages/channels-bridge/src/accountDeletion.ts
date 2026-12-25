import { BridgeError, type D1Database, type D1PreparedStatement } from "./types.ts";

/** The reason goat-cloud sends when a person deletes their account. Every other reason keeps the stored channel data. */
export const ACCOUNT_DELETED_REASON = "account_deleted";

/**
 * SQL condition for writes that store account data; binds the account ID. The revocation row and the purge commit in one
 * transaction, so a write either lands before the purge and is erased by it, or fails this condition.
 */
export const ACCOUNT_NOT_DELETED_SQL =
  "NOT EXISTS (SELECT 1 FROM revocations WHERE sub = ? AND reason = 'account_deleted')";

export function accountDeletedError(): BridgeError {
  return new BridgeError(403, ACCOUNT_DELETED_REASON, "This GOAT account has been deleted");
}

export async function isAccountDeleted(db: D1Database, accountId: string): Promise<boolean> {
  const row = await db
    .prepare("SELECT revocation_id FROM revocations WHERE sub = ? AND reason = 'account_deleted'")
    .bind(accountId)
    .first<{ readonly revocation_id: string }>();
  return row !== null;
}

/** Runs an INSERT guarded by ACCOUNT_NOT_DELETED_SQL and refuses the request when the account is deleted. */
export async function insertUnlessAccountDeleted(statement: D1PreparedStatement): Promise<void> {
  const result = await statement.run();
  if ((result.meta.changes ?? 0) === 0) {
    throw accountDeletedError();
  }
}

/**
 * Deletes everything stored for a deleted account: bindings (workspaces, servers, chats and direct-message user IDs, in
 * any status), queued deliveries, unfinished sign-ins and the channel cache of its Discord servers. Run as one batch.
 *
 * `writtenUpTo` limits the purge to rows written by then. An event read after it expired passes its expiry: no
 * entitlement of the deleted account outlives that, so a later row belongs to a new sign-in under the same ID.
 */
export function prepareAccountPurge(
  db: D1Database,
  accountId: string,
  writtenUpTo: number = Number.MAX_SAFE_INTEGER,
): readonly D1PreparedStatement[] {
  return [
    // Deliveries queued before migration 0003 name no account, so they are matched by the workspace, server or chat in
    // the frame. Needs the bindings, so it runs before they go.
    db
      .prepare(
        "DELETE FROM pending_webhook_deliveries WHERE account_id = '' AND created_at <= ? " +
          "AND EXISTS (SELECT 1 FROM channel_bindings WHERE account_id = ? " +
          "AND channel_bindings.platform = pending_webhook_deliveries.platform " +
          "AND external_scope_id = COALESCE(json_extract(payload_json, '$.event.externalScopeId'), json_extract(payload_json, '$.chatId')))",
      )
      .bind(writtenUpTo, accountId),
    db
      .prepare(
        "DELETE FROM discord_channel_guilds WHERE guild_id IN " +
          "(SELECT external_scope_id FROM channel_bindings WHERE platform = 'discord' AND account_id = ?)",
      )
      .bind(accountId),
    // A webhook can revoke a binding after the cutoff (Slack uninstall), so a revoked one goes whatever its time.
    db
      .prepare("DELETE FROM channel_bindings WHERE account_id = ? AND (updated_at <= ? OR status != 'active')")
      .bind(accountId, writtenUpTo),
    // A webhook can also bind a managed bot after the cutoff. It belongs to the chat that created it, so it goes with it.
    db
      .prepare(
        "DELETE FROM channel_bindings WHERE account_id = ? AND platform = 'telegram' AND external_scope_id LIKE 'managed_bot:%' " +
          "AND NOT EXISTS (SELECT 1 FROM channel_bindings AS chat WHERE chat.account_id = ? AND chat.platform = 'telegram' " +
          "AND chat.external_scope_id NOT LIKE 'managed_bot:%')",
      )
      .bind(accountId, accountId),
    // Webhooks kept queueing for the old bindings after the cutoff. Without a newer binding they are all the old account's.
    db
      .prepare(
        "DELETE FROM pending_webhook_deliveries WHERE account_id = ? " +
          "AND (created_at <= ? OR NOT EXISTS (SELECT 1 FROM channel_bindings WHERE account_id = ?))",
      )
      .bind(accountId, writtenUpTo, accountId),
    db.prepare("DELETE FROM pending_oauth WHERE account_id = ? AND created_at <= ?").bind(accountId, writtenUpTo),
    db.prepare("DELETE FROM pending_deeplinks WHERE account_id = ? AND created_at <= ?").bind(accountId, writtenUpTo),
    db.prepare("DELETE FROM telegram_bound_handoffs WHERE account_id = ? AND bound_at <= ?").bind(accountId, writtenUpTo),
  ];
}
