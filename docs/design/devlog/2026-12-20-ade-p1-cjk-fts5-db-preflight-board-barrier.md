# ADE P1: CJK FTS5 Bigram Index, Giant SQLite Migration Preflight, Board Wake Followup Barrier, and `thread.list(clientRequestId)`

Base: `origin/goat2` (`a80e8006ed2d3966d4bc2fbb53b51e29626ad519`, rebased from `a83b2e181117288789f6011d8406360c98ea633a`)
Branch: `feat/ade-cjk-bigram-db-preflight-board-barrier`
Work Class: C4 (shared wire contracts + SQLite schema migrations & storage preflight + actor queue ordering + MCP catalog/dispatch)

## Summary of 4 P1 Upgrades

1. **Conditional 2-char CJK FTS5 bigram index**
   - **`crates/goat2-client-cache`** (`shell_store/mod.rs`, `shell_store/query.rs`, `store.rs`, `sibling_store.rs`): Added nullable `cjk_bigrams TEXT` column on `shell_cards` (with algorithmic Hangul NFD->NFC composition so macOS APFS decomposed Hangul matches NFC queries), external-content FTS5 virtual table `shell_cards_cjk_bigram_fts` (`tokenize='unicode61'`), and 4 conditional triggers (`WHEN new.cjk_bigrams IS NOT NULL` / `WHEN old.cjk_bigrams IS NOT NULL`, with `old.cjk_bigrams IS NOT new.cjk_bigrams` on UPDATE). English/ASCII rows keep `cjk_bigrams = NULL` and fire zero triggers (zero rows in `shell_cards_cjk_bigram_fts`). Bumped `SCHEMA_VERSION` / `CONVERSATION_SCHEMA_VERSION` `2 -> 3` with an atomic v2->v3 backfill inside `ensure_schema`. Routed 2-char CJK tokens in `shell_store/query.rs` through `INNER JOIN shell_cards_cjk_bigram_fts`, proven via `EXPLAIN QUERY PLAN` (fail-first RED->GREEN).
   - **`crates/goat2-host-search`** (`search/mod.rs`, `search/backfill.rs`): Added nullable `cjk_bigrams TEXT` column on `messages` (`SCHEMA_VERSION` `"7" -> "8"`) and split `PAIR_TRIGGER_SCHEMA` conditional triggers (`WHEN new.indexed = 1 AND new.cjk_bigrams IS NOT NULL` / `WHEN old.indexed = 1 AND old.cjk_bigrams IS NOT NULL`) as the single source of truth for `pair_search`, eliminating imperative `write_pairs` / `DELETE FROM pair_search` drift and keeping English/ASCII rows at `NULL` (zero trigger fires, zero `pair_search` entries). Safe in-place migration preserved for v5/v7 indexes and trigger drop/recreate wrapped inside `rebuild()`.
   - **`crates/goat2-thread-store/src/find.rs`**: Added focused 2-char Korean/Japanese/Chinese (`"배포"`, `"프리즈"`, `"검색"`, `"設定"`, `"搜索"`) and English regression test for in-thread `find_in_lines`.

2. **Giant SQLite (`>= 32 GiB`) migration preflight & WAL-exit rollback helper**
   - **`crates/goat2-thread-store/src/sqlite_space.rs`**: Added `DEFAULT_MIGRATION_PREFLIGHT_MAX_BYTES` (`32 GiB`), `MigrationPreflightReport`, `MigrationPreflightError`, `sqlite_db_and_wal_bytes`, and `check_migration_preflight` (fails closed when `db_bytes + wal_bytes >= max_bytes` with actionable error naming path, DB bytes, WAL bytes, total, and threshold).
   - Added `exit_wal_for_rollback(conn)` using `PRAGMA locking_mode = EXCLUSIVE` + `BEGIN EXCLUSIVE; COMMIT;` + `PRAGMA wal_checkpoint(TRUNCATE)` (`busy == 0`) + `PRAGMA journal_mode = DELETE` (verified `"delete"`) behind an RAII guard that rolls back uncommitted work, restores `PRAGMA locking_mode = NORMAL`, and executes a pager-touching read (`SELECT 1 FROM sqlite_master LIMIT 1`) so the OS exclusive lock is always released on both success and failure paths.
   - Wired configurable `StoreOptions::migration_preflight_max_bytes` through `Index::open_with_preflight_limit`, `Index::recreate_with_preflight_limit` (running preflight BEFORE WAL checkpoint / backup / unlink), `Store::open_inner` (`lifecycle.rs`), and `SearchIndex::open_with_migration_preflight_limit` (`goat2-host-search`).

3. **`board_wake.rs` pending `Followup` ordering barrier**
   - **`crates/goat2-host-ports/src/thread_rules.rs`** & **`crates/goat2-host-core/src/core/actor/board_wake.rs`**: Added `is_followup_barrier` (`q.mode == InputMode::Followup && !is_board_wake(q)`) and FIFO-prefix `steerable_wakes_before_barrier` in `goat2-host-ports::thread_rules`. `Actor::board_wake` refuses to steer newly arriving urgent/goal wakes when a pending `Followup` barrier sits in `self.pending()` (queuing them behind the barrier instead and deduplicating `urgent_wakes`), and `Actor::steer_board_wakes` stops at the first pending `Followup` barrier so wakes queued behind follow-up turns cannot jump ahead while wakes queued before the barrier still steer.

4. **`thread.list(clientRequestId)` idempotent read-only lookup**
   - **`crates/goat2-contracts`** & **`packages/contracts-rs`**: Added `ThreadListMcpInput` and `ThreadListDetail` (`mcp_ops/thread_list.rs`), registered in `codegen.rs`, `codegen/typescript.rs`, and `codegen/schemas.rs`, and blessed via `GOAT2_CONTRACTS_BLESS=1`.
   - **`crates/goat2-host-api`** & **`crates/goat2-host-mcp-catalog`**: Added `#[serde(default, skip_serializing_if = "Option::is_none")] pub client_request_id: Option<String>` to `ThreadListArgs` and placed `clientRequestId` after the first 3 properties of `thread.list` in `registry.json` (`+0 B` prompt budget).
   - **`crates/goat2-host-peer`**, **`crates/goat2-host-ports`**, & **`crates/goat2-host-core`**: Added `MESH_CAP_REMOTE_LIST_CLIENT_REQUEST_ID` (`remote_dispatch.list_client_request_id/1`) gating remote `ListThreads` when `clientRequestId` is set (failing closed with `remote_outdated` on older peers). Implemented strictly caller- and peer-isolated read-only lookup (`client_request_candidate_ids` in `goat2-host-ports::core::thread_list` + `resolve_client_request_candidates` in `goat2-host-core::core::thread_list`) resolving local `thread.start`, local `thread.launch`, and peer-scoped remote launches without mutating state or leaking across callers/peers.

## Verification & Gates

- **Phase A Independent Review (`antigravity/gemini-4-neon`, `thought_level: "high"`)**: Audited 4-layer wiring and surfaced 5 P0 items (lockstep `CONVERSATION_SCHEMA_VERSION` + v2->v3 backfill, split `PAIR_TRIGGER_SCHEMA` single-source-of-truth triggers in `goat2-host-search`, `peer.node_id` isolation in `remote_list.rs`, `ThreadKind::Worker` visibility for explicit `clientRequestId` lookup, and `valid_id_token` validation before remote dispatch) — all resolved in Phase B.
- **Fail-first RED -> GREEN**:
  - RED: `cargo test --locked -p goat2-client-cache --test shell_store cjk_two_char_queries_use_conditional_fts5_bigram_index_with_zero_ascii_overhead` failed prior to FTS5 bigram implementation (`SEARCH c USING INDEX idx_shell_cards_archived_order`).
  - GREEN:
    - `cargo test --locked -p goat2-client-cache --test shell_store` — 8 passed, 0 failed
    - `cargo test --locked -p goat2-client-cache --test sibling_store_seam` — 4 passed, 0 failed
    - `cargo test --locked -p goat2-client-cache --test kv_store` — 2 passed, 0 failed
    - `cargo test --locked -p goat2-client-ffi --test m1_scaffold_seams` — 6 passed, 0 failed
    - `cargo test --locked -p goat2-client-ffi --lib cache_shell_ffi::tests` — 4 passed, 0 failed
    - `cargo test --locked -p goat2-thread-store --lib sqlite_space` — 17 passed, 0 failed
    - `cargo test --locked -p goat2-thread-store --lib find::tests::two_char_cjk` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host-search --lib substring_tests` — 24 passed, 0 failed (includes `conditional_cjk_bigram_triggers_index_korean_japanese_chinese_and_skip_ascii_rows`, `search_index_open_fails_closed_before_destructive_recreate_above_preflight_threshold`, and fail-first RED->GREEN `missing_pair_search_recovery_on_schema_v8_repopulates_cjk_bigrams`)
    - `cargo test --locked -p goat2-host-search --lib cjk_pair_migration_resumes_and_preserves_writes_and_rebuild` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host-search --lib cjk_upgrade_migrates_cached_messages_when_thread_backfill_stalls` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-contracts --test generated` — 7 passed, 0 failed (zero drift without bless)
    - `cargo test --locked -p goat2-contracts --lib thread_list` — 1 passed, 0 failed
    - `pnpm --filter @goat2/contracts-rs typecheck` — exit 0
    - `cargo test --locked -p goat2-host-mcp registry_schema` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host-mcp registry_examples` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host-ports --lib thread_rules` — 5 passed, 0 failed
    - `cargo test --locked -p goat2-host-ports --lib client_request_id_tests` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host-mcp-dispatch --lib thread_list_client_request_id_reconciles_launch_and_start_read_only_and_isolates_callers` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host --no-default-features --test board_actor_wake an_urgent_board_wake_does_not_race_ahead_of_a_pending_followup` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host --no-default-features --test board_actor_wake an_urgent_board_wake_steers_into_a_normal_turn` — 1 passed, 0 failed
    - `cargo test --locked -p goat2-host --no-default-features --test board_actor_wake routine_board_wakes_wait_for_a_normal_turn_to_end_in_one_row_per_board` — 1 passed, 0 failed
- **Phase C Independent Review (`antigravity/gemini-4-neon`, `thought_level: "high"`)**:
  - Round 1 (`CHANGES_REQUIRED`): Surfaced 1 P1 bug in `goat2-host-search` (`Some(SCHEMA_VERSION)` reopening a schema v8 index with a missing `pair_search` table failed to reset `messages.cjk_bigrams = NULL` before trigger-driven `migrate_pairs_batch` repopulation) and 1 non-blocking P2 (remote peer-RPC integration test for `thread.list(clientRequestId)`).
  - Fixed P1 with fail-first RED (`left: 0, right: 3`) -> GREEN regression test `missing_pair_search_recovery_on_schema_v8_repopulates_cjk_bigrams` and re-verified `goat2-host-search` tests + clippy + ratchets + discipline.
  - Round 2 Verdict: **`APPROVE`** (0 P0 / 0 P1 open, strict clean-room PASS, `discipline: 0 finding(s)`).
- **Static & Ratchet Gates**:
  - `cargo fmt --check` — exit 0
  - `cargo clippy --locked -p goat2-thread-store -p goat2-client-cache -p goat2-client-ffi -p goat2-host-search -p goat2-contracts -p goat2-host-api -p goat2-host-peer -p goat2-host-mcp-catalog -p goat2-host-ports -p goat2-host-core -p goat2-host-mcp -p goat2-host-mcp-dispatch --all-targets -- -D warnings` + `cargo clippy --locked -p goat2-host --no-default-features --test board_actor_wake -- -D warnings` — exit 0
  - `pnpm check:ratchets` — exit 0 (ZERO ceiling raises; `host-core-src-lines: 91443/91495` with +52 headroom / net `-32` lines in `crates/goat2-host-core/src` vs `origin/goat2` `a80e8006e`, `goat2-host-src-lines: 14326/14339`, `rust-file-lines-over-1000: 133/134`, `prompt-budget: 15119/15129`)
  - `node scripts/check-discipline.ts origin/goat2 HEAD` — `discipline: 0 finding(s)`
- **NOT RUN (owned by remote PR CI per focused-local-tests directive)**:
  - Full-workspace Rust test sweep (`cargo test --workspace`), full `goat2-host` binary link with default `semantic-onnx` feature (this Linux host omits `-lstdc++` from default linker path), and unrelated web/mobile Vitest suites.
