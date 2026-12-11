-- GOAT 2 Zero-Egress Channels Bridge D1 schema (v1).
-- All provider scope ownership, anti-replay nonces, OAuth handoffs, revocations,
-- active host sessions, pending terminations, channel-guild cache, and webhook dedup.

CREATE TABLE IF NOT EXISTS channel_bindings (
  platform TEXT NOT NULL,            -- 'slack' | 'discord' | 'telegram'
  external_scope_id TEXT NOT NULL,   -- provider-verified team_id | guild_id | chat_id
  account_id TEXT NOT NULL,
  host_node_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  status TEXT NOT NULL,              -- 'active' | 'revoked'
  version INTEGER NOT NULL DEFAULT 1,
  bound_at INTEGER NOT NULL,
  updated_at INTEGER NOT NULL,
  PRIMARY KEY (platform, external_scope_id)
);

CREATE INDEX IF NOT EXISTS idx_channel_bindings_owner
  ON channel_bindings (account_id, host_node_id, platform, status);

CREATE TABLE IF NOT EXISTS spent_nonces (
  nonce TEXT PRIMARY KEY,
  purpose TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  spent_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_spent_nonces_expires
  ON spent_nonces (expires_at);

CREATE TABLE IF NOT EXISTS pending_oauth (
  handoff_code TEXT PRIMARY KEY,
  kind TEXT NOT NULL,                -- 'pkce' | 'handoff'
  platform TEXT NOT NULL,
  account_id TEXT NOT NULL,
  host_node_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  host_state_hash TEXT NOT NULL,
  external_scope_id TEXT NOT NULL,
  payload_json TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_oauth_expires
  ON pending_oauth (expires_at);

CREATE TABLE IF NOT EXISTS pending_deeplinks (
  nonce TEXT PRIMARY KEY,
  platform TEXT NOT NULL,
  account_id TEXT NOT NULL,
  host_node_id TEXT NOT NULL,
  connection_id TEXT NOT NULL,
  bot_id TEXT NOT NULL,
  expires_at INTEGER NOT NULL,
  created_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_pending_deeplinks_expires
  ON pending_deeplinks (expires_at);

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

CREATE TABLE IF NOT EXISTS revocations (
  revocation_id TEXT PRIMARY KEY,
  event_id INTEGER NOT NULL DEFAULT 0,
  epoch TEXT NOT NULL DEFAULT '',
  jti TEXT NOT NULL DEFAULT '',
  sub TEXT NOT NULL DEFAULT '',
  node_id TEXT NOT NULL DEFAULT '',
  revoked_at INTEGER NOT NULL,
  expires_at INTEGER NOT NULL,
  reason TEXT NOT NULL DEFAULT ''
);

CREATE INDEX IF NOT EXISTS idx_revocations_jti
  ON revocations (jti, expires_at);

CREATE INDEX IF NOT EXISTS idx_revocations_sub
  ON revocations (sub, expires_at);

CREATE INDEX IF NOT EXISTS idx_revocations_node
  ON revocations (node_id, expires_at);

CREATE INDEX IF NOT EXISTS idx_revocations_expires
  ON revocations (expires_at);

CREATE TABLE IF NOT EXISTS revocation_sync_meta (
  id INTEGER PRIMARY KEY CHECK (id = 1),
  epoch TEXT NOT NULL DEFAULT '',
  last_event_id INTEGER NOT NULL DEFAULT 0,
  last_synced_at INTEGER,
  updated_at INTEGER NOT NULL
);

CREATE TABLE IF NOT EXISTS active_host_sessions (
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

CREATE TABLE IF NOT EXISTS pending_terminations (
  node_id TEXT NOT NULL,
  revocation_id TEXT NOT NULL,
  attempts INTEGER NOT NULL DEFAULT 0,
  created_at INTEGER NOT NULL,
  PRIMARY KEY (node_id, revocation_id)
);

CREATE INDEX IF NOT EXISTS idx_pending_terminations_created
  ON pending_terminations (created_at);

CREATE TABLE IF NOT EXISTS discord_channel_guilds (
  channel_id TEXT PRIMARY KEY,
  guild_id TEXT NOT NULL,
  channel_type INTEGER NOT NULL DEFAULT 0,
  verified_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_discord_channel_guilds_guild
  ON discord_channel_guilds (guild_id);

CREATE TABLE IF NOT EXISTS webhook_dedup (
  dedup_key TEXT PRIMARY KEY,
  platform TEXT NOT NULL,
  expires_at INTEGER NOT NULL
);

CREATE INDEX IF NOT EXISTS idx_webhook_dedup_expires
  ON webhook_dedup (expires_at);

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
