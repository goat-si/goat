# Usage Ledger SQLite Rollup Dedup, `UsageProvider::from_stored`, and Monolith Splits (D4)

## Goal
Eliminate duplicated live/frozen rollup bucket SQL and `meta` helpers in
`crates/goat2-host-engines/src/providers/usage_ledger/`, fix the P2 `UsageProvider` stored-string
drift with a compile-time exhaustive round-trip guard, and split the two `>1,000`-line monoliths
(`ledger_db.rs` 1,803L and `ledger_db_rollup.rs` 1,769L) into cohesive child modules — clearing 2
files from `rust-file-lines-over-1000` while preserving 100% of C3 SQLite/rollup invariants.

## Baseline & Audit Evidence
- Baseline commit: `51d05d1650` on `origin/goat2` (2026-12-29).
- Observed baseline sizes (`wc -l`):
  - `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db.rs`: 1,803 lines
  - `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db_rollup.rs`: 1,769 lines
  - `crates/goat2-host-engines/src/providers/usage_ledger/ledger_db_query.rs`: 371 lines
  - `crates/goat2-host-engines/src/providers/usage_ledger/types.rs`: 810 lines
- Observed baseline ratchets (`pnpm check:ratchets` on `51d05d1650`):
  - `rust-file-lines-over-1000`: `116 / 118`
  - `rust-production-unwrap-expect`: `1222 / 1610`
  - `host-core-src-lines`: `81087 / 81182`
- Audited duplication & drift sites (`51d05d1650`):
  - Live vs frozen bucket upsert/load SQL: `ledger_db_rollup.rs:561-668` vs `ledger_db_rollup.rs:1377-1479`, plus repeated 20-column table DDL (`SCHEMA_FROZEN_ROLLUPS` vs `SCHEMA_V2`) and live bucket streaming (`query_snapshot_from_rollups` vs `query_bucket_from_rollups`).
  - Metadata helpers `meta_get`/`meta_set`: duplicated verbatim in `ledger_db.rs:391-405` and `ledger_db_rollup.rs:252-266`.
  - Hand-written `provider_from_str` tables: duplicated in `ledger_db_query.rs:41` and `ledger_db_rollup.rs:195` (used at `ledger_db_rollup.rs:982,996` and `ledger_db_query.rs:72`), drifting independently from `UsageProvider::as_str` in `types.rs:92`.
  - Research gate (`RESEARCH-GATE-01`): skipped external fan-out because this is a strictly internal revertible Rust refactor with pinned C3 invariants and zero external dependencies.

## Decisions
1. **Unified `BucketTable` enum (`ledger_db_rollup/bucket.rs`)**: Parameterize `load_bucket`, `upsert_bucket_row`, `read_rollup_row`, and `SELECT` queries over `BucketTable::{Live, Frozen}` using compile-time `concat!` SQL macros (zero runtime allocation for `prepare_cached`). Preserves the critical empty-bucket distinction: empty `Live` deletes its row from `rollup_session_buckets`, while empty `Frozen` is a no-op on `rollup_frozen_buckets`. Preserves 16-byte little-endian `i128` pico-dollar blobs (pinned by raw SQLite BLOB byte assertions in unit tests), all cooperative cancellation checks (`SQLITE_INTERRUPT`), and `DB_SCHEMA_VERSION = 2`.
2. **Unified metadata & SQL helpers**: `meta_get` and `meta_set` live once in `ledger_db.rs` and are imported by `ledger_db_rollup.rs` and `ledger_db_rollup/prune.rs`; `cancelled_sql_error`, `to_i64`, `to_u64`, and `qualified_event_columns` are shared from `ledger_db_query.rs`; `rollup_bucket_table_ddl!` deduplicates the 20-column table DDL in `SCHEMA_FROZEN_ROLLUPS` and `SCHEMA_V2`; `SELECT_RESOLVED_KEY*` compile-time SQL constants eliminate per-call `format!` allocations; `stream_live_buckets` deduplicates live bucket streaming in `ledger_db_rollup/query.rs`; `run_with_valid_rollups` deduplicates read/rebuild transaction promotion in `ledger_db/query.rs`; `dirty_bucket_mut` uses `HashMap::entry` to eliminate 4 `.expect("loaded")` calls and redundant key clones on hit.
3. **Single-source `UsageProvider::from_stored` beside `as_str` (`types.rs`)**: `impl_usage_provider_stored!` generates `UsageProvider::ALL`, `UsageProvider::as_str`, and `UsageProvider::from_stored` from one list, enforcing compile-time exhaustiveness via `as_str`'s `match self` so adding any new variant fails compilation until all three are updated together. Verified by `usage_provider_stored_round_trip_is_exhaustive`. Deleted both duplicate `provider_from_str` helpers. Kept Muse mapped to `UsageProvider::Other` in `scanner/discover.rs` (untouched).
4. **Cohesive Rust 2018+ module splits (zero changes outside `UL/` write scope)**:
   - `ledger_db.rs` (296L) + `ledger_db/{cursors.rs (461L), lifecycle.rs (417L), query.rs (213L), scan.rs (482L)}`
   - `ledger_db_rollup.rs` (247L) + `ledger_db_rollup/{bucket.rs (597L, incl. 112L tests), maintenance.rs (304L), prune.rs (284L), query.rs (279L)}`
   - `ledger_db_query.rs`: 371L -> 366L; `types.rs`: 810L -> 863L (incl. 29L tests).
   - Net production lines in `ledger_db_rollup*`: `1,769 -> 1,599` (`-170` prod lines).
   - `scripts/ratchets.json` intentionally untouched (outside lane write scope; coordinator lowers ceilings on batch merge).

## Cross-Model Review
- **Round 1** (independent C3 review via Codex `anthropic/claude-opus-5-6` `high`, `full-access`, on `01c32861171` vs `51d05d1650`): **PASS (0 P0, 0 P1)**, 1 P2 + 3 P3s reported.
  - Fixed P2 (`types.rs`): replaced separate `ALL`/`as_str`/`from_stored` tables with single-source `impl_usage_provider_stored!` macro so adding any variant fails compilation until `ALL`, `as_str`, and `from_stored` are all updated together.
  - Fixed P3 (`ledger_db_rollup/bucket.rs`): added direct SQLite raw BLOB byte assertions (`to_le_bytes()`) for positive and negative 16-byte `i128` pico-dollar costs across both Live and Frozen tables.
  - Fixed P3 (`ledger_db_rollup/maintenance.rs`, `query.rs`): replaced per-call `format!` resolved-key queries with compile-time `SELECT_RESOLVED_KEY*` `&'static str` constants and switched `dirty_bucket_mut` to `HashMap::entry` to avoid per-hit key clones.
  - Fixed P3 (devlog): updated with observed commit SHAs, discipline check output, and review record.
  - GOAT 1 check: N/A (SQLite usage ledger is GOAT 2-only PERF-P1-02; absent at `916b5ccc1b2`).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/usage-ledger-rollup-dedup-and-splits` | D4 usage-ledger dedup & split lane | `crates/goat2-host-engines/src/providers/usage_ledger/{ledger_db*,types.rs}` + devlog | `01c32861171` (R1 reviewed) + review-polish commit (2026-12-29) |

## Verification Proofs
All checks run fresh on the final review-polished code (2026-12-29):
- `scripts/disk-preflight.sh` -> exit 0 (`115 GB free`, `kache 2.4.0` ok)
- `cargo fmt --all -- --check` -> exit 0
- `cargo clippy --locked --all-targets -p goat2-host-engines -- -D warnings` -> exit 0 (0 warnings)
- `RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-engines` -> exit 0 (`526` unit + `8` integration = `534` passed, `0` failed, incl. `usage_provider_stored_round_trip_is_exhaustive` and `empty_live_bucket_deletes_row_while_empty_frozen_bucket_does_nothing`)
- `pnpm check:ratchets` -> exit 0 (`rust-file-lines-over-1000`: `116 -> 114 / 118`, 2 files cleared; `rust-production-unwrap-expect`: `1222 -> 1218 / 1610`; `host-core-src-lines`: `81087 / 81182`, 0 lines changed)
- `python3 scripts/check-layers.py --manifests` -> exit 0 (`80 crates, 0 without a layer, 0 layer violations`)
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> exit 0 (`0 finding(s)`)
- Replacement check (`rg -n "fn provider_from_str|fn load_frozen_bucket|fn upsert_frozen_bucket_row|fn load_stored_bucket" crates/goat2-host-engines/src/providers/usage_ledger/` and `rg -n "fn meta_get|fn meta_set"`) -> `0` duplicate helpers remaining; single `meta_get`/`meta_set` in `ledger_db.rs:121,129`
- `.dSYM` check (`ls -d target/debug/deps/*.dSYM 2>/dev/null | wc -l`) -> `0`
- `NOT RUN:` full workspace `cargo test --workspace` (scoped to `goat2-host-engines` per lane brief); Linux/Windows CI (runs on PR Fast Gate / `ci:train`).

## Open Gaps
1. Stage 1 Batch/Train policy: PR opened against `goat2` (do not merge; `[GOAT2GOAT]` batch-merges via `ci:train` and lowers `rust-file-lines-over-1000` ceiling).
