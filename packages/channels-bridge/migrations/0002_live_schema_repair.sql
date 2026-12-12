-- Migration 0002: repair the live goat2-channels-db schema.
--
-- 0001_init.sql was edited after it had already been applied to the live database, and D1 never
-- re-runs an applied migration. The live database therefore kept the first shape of
-- active_host_sessions (one row per node, keyed by node_id, no session_id) and lacked
-- telegram_bound_handoffs, pending_webhook_deliveries and four indexes, so host connects, Telegram
-- /start handoffs and offline webhook delivery failed there. This brings any database, old or
-- fresh, to the 0001_init.sql shape. Applied migrations are never edited again: schema changes go
-- in a new numbered file.

-- active_host_sessions maps live host sockets to node/account/jti for revocation fan-out. It is
-- recreated rather than migrated column by column, which is only lossless while it is empty: on the
-- live database every host connect was refused (503 revocation_unconfigured) and a fresh database
-- has no sessions yet. The guard aborts the whole migration if any session row exists, so a drop
-- can never make a connected host undiscoverable to revocation.
CREATE TABLE _migration_0002_guard (session_rows INTEGER NOT NULL CHECK (session_rows = 0));
INSERT INTO _migration_0002_guard (session_rows) SELECT COUNT(*) FROM active_host_sessions;
DROP TABLE _migration_0002_guard;

DROP TABLE IF EXISTS active_host_sessions;

CREATE TABLE active_host_sessions (
  session_id TEXT PRIMARY KEY,
  node_id TEXT NOT NULL,
  account_id TEXT NOT NULL,
  jti TEXT NOT NULL,
  connected_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_active_host_sessions_node
  ON active_host_sessions (node_id);

CREATE INDEX IF NOT EXISTS idx_active_host_sessions_account
  ON active_host_sessions (account_id);

CREATE INDEX IF NOT EXISTS idx_active_host_sessions_jti
  ON active_host_sessions (jti);

CREATE TABLE IF NOT EXISTS telegram_bound_handoffs (
  handoff_code TEXT PRIMARY KEY,
  nonce TEXT NOT NULL,
  account_id TEXT NOT NULL,
  host_node_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  bot_id TEXT NOT NULL,
  chat_id TEXT NOT NULL,
  telegram_user_id TEXT NOT NULL,
  chat_title TEXT NOT NULL,
  bot_username TEXT NOT NULL,
  binding_version INTEGER NOT NULL DEFAULT 1,
  bound_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_telegram_bound_handoffs_expires
  ON telegram_bound_handoffs (expires_at);

CREATE TABLE IF NOT EXISTS pending_webhook_deliveries (
  delivery_id TEXT PRIMARY KEY,
  node_id TEXT NOT NULL,
  platform TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  created_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_webhook_deliveries_node_created
  ON pending_webhook_deliveries (node_id, created_at);

CREATE INDEX IF NOT EXISTS idx_pending_webhook_deliveries_expires
  ON pending_webhook_deliveries (expires_at);
