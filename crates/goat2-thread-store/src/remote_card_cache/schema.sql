CREATE TABLE remote_cache_meta (
    key TEXT PRIMARY KEY NOT NULL,
    value TEXT NOT NULL
) WITHOUT ROWID;
CREATE TABLE remote_machines (
    node_id TEXT PRIMARY KEY NOT NULL,
    name TEXT,
    generation TEXT,
    remote_epoch TEXT NOT NULL,
    remote_seq INTEGER NOT NULL,
    local_seq INTEGER NOT NULL DEFAULT 0,
    last_synced_at_ms INTEGER NOT NULL,
    counts_json TEXT,
    detached INTEGER NOT NULL DEFAULT 0,
    detached_at_ms INTEGER,
    tombstone_floor INTEGER
);
CREATE TABLE remote_cards (
    node_id TEXT NOT NULL REFERENCES remote_machines(node_id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    status TEXT NOT NULL,
    updated_at_ms INTEGER NOT NULL,
    card_seq INTEGER NOT NULL,
    pinned INTEGER NOT NULL DEFAULT 0,
    eviction_tier INTEGER NOT NULL DEFAULT 0,
    card_json TEXT NOT NULL,
    PRIMARY KEY (node_id, thread_id)
) WITHOUT ROWID;
CREATE TABLE remote_tombstones (
    node_id TEXT NOT NULL REFERENCES remote_machines(node_id) ON DELETE CASCADE,
    thread_id TEXT NOT NULL,
    deleted_at_seq INTEGER NOT NULL,
    deleted_at_ms INTEGER NOT NULL,
    PRIMARY KEY (node_id, thread_id)
) WITHOUT ROWID;

CREATE INDEX idx_remote_cards_page ON remote_cards(status, updated_at_ms DESC, node_id, thread_id);
CREATE INDEX idx_remote_cards_all ON remote_cards(updated_at_ms DESC, node_id, thread_id);
CREATE INDEX idx_remote_cards_machine ON remote_cards(node_id, updated_at_ms DESC, thread_id);
CREATE INDEX idx_remote_cards_machine_status
    ON remote_cards(node_id, status, updated_at_ms DESC, thread_id);
CREATE INDEX idx_remote_cards_evict
    ON remote_cards(node_id, pinned, eviction_tier, updated_at_ms ASC, thread_id DESC);
CREATE INDEX idx_remote_tombstones_gc ON remote_tombstones(node_id, deleted_at_seq, thread_id);
