-- Migration 0003: name the account that owns each queued webhook delivery, so deleting an account erases exactly its own
-- queue (a host node can change accounts, and a scope can move to another node). Apply before deploying the Worker
-- that writes the column. Rows queued earlier keep '' and expire within 24 hours; until then a deletion finds
-- them through the workspace, server or chat in the stored frame.
ALTER TABLE pending_webhook_deliveries ADD COLUMN account_id TEXT NOT NULL DEFAULT '';

CREATE INDEX IF NOT EXISTS idx_pending_webhook_deliveries_account
  ON pending_webhook_deliveries (account_id);
