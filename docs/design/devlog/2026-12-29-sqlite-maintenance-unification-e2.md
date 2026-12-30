# SQLite Maintenance Unification and 3 Rust Monolith Decompositions (Audit E Lane E2)

## Goal
Unify all hand-rolled `maintain_sqlite` / `PRAGMA incremental_vacuum` + `PRAGMA wal_checkpoint`
helpers into a single shared helper with a `vacuum_pages > 0` guard (preventing SQLite's
unbounded `PRAGMA incremental_vacuum(0)` bug), and decompose 3 remaining >1,000-line Rust
monoliths (`scheduled_tasks/store.rs`, `remote_card_cache.rs`, `slack/mod.rs`) into focused
submodules under `<= 1,000` lines each.

## Baseline & Audit Evidence
- Pre-rebase baseline `origin/goat2`: `d3a821103c17ffdd03059c1f3cab91d1432fbe56`; rebased onto `origin/goat2`: `2123945b07` (Train #4, 2026-12-29).
- Observed `rust-file-lines-over-1000`: `111 / 118` pre-Train #4 (`108 / 118` pre-rebase -> `97 / 118` after rebase onto `2123945b07`, dropping by 3 from the 3 monolith splits).
- Observed 3 target >1,000L monoliths:
  - `crates/goat2-host-ports/src/scheduled_tasks/store.rs`: 2,336 lines
  - `crates/goat2-thread-store/src/remote_card_cache.rs`: 1,466 lines
  - `crates/goat2-host-channels/src/slack/mod.rs`: 1,116 lines
- Observed hand-rolled `maintain_sqlite` / maintenance functions:
  - `goat2-host-kit`: added shared `maintain_sqlite`, `maintain_sqlite_with`, and
    `SqliteMaintenanceConfig` in `crates/goat2-host-kit/src/sqlite_journal.rs`.
  - Red -> green proof on `vacuum_pages == 0`: `maintain_sqlite_zero_vacuum_pages_does_not_reclaim_freelist`
    failed before the guard (`assertion left == right failed: before=67, after=0`) and passed after
    guarding `config.vacuum_pages > 0`.
  - Host crates (Layer 1+) switched to `goat2_host_kit::sqlite_journal::maintain_sqlite`:
    `crates/goat2-host-gateway/src/gateway/store/sqlite.rs`,
    `crates/goat2-host-ports/src/mcp/keys.rs`,
    `crates/goat2-host-ports/src/scheduled_tasks/store.rs`,
    `crates/goat2-host-memory/src/memory/bot_notes.rs` (removing duplicate from `index.rs`),
    `crates/goat2-host-search/src/search/sqlite.rs` (re-export keeps `search/mod.rs` untouched),
    `crates/goat2-host-channels/src/slack/mod.rs` (re-export keeps `slack/outbox.rs` untouched),
    `crates/goat2-host-channels/src/telegram/mod.rs`,
    `crates/goat2-host-channels/src/discord/config_store.rs`.
  - Layer 0 (`goat2-memory`): cannot depend on `goat2-host-kit` (Layer 1) per
    `scripts/check-layers.py`; unified `external.rs`, `index.rs`, and `sync_db/maintenance.rs` onto
    `crates/goat2-memory/src/sqlite_maintain.rs` with the same `vacuum_pages > 0` guard and
    regression test (`maintain_sqlite_zero_vacuum_pages_skips_freelist_reclaim`).
  - Layer 0 (`goat2-thread-store`): `remote_card_cache.rs` already uses `sqlite_space::incremental_vacuum`,
    which guards `max_pages > 0` (`crates/goat2-thread-store/src/sqlite_space.rs`).
- Allowlist checks before splits:
  - `scripts/secret-access.tsv`: `FileSecretStore::open` remains in `crates/goat2-host-channels/src/slack/mod.rs`.
  - `scripts/perf-guards-allowlist.json`: `ScheduleStore::open` remains in
    `crates/goat2-host-ports/src/scheduled_tasks/store.rs`.
- Excluded open-PR files kept untouched: `usage_ledger/ledger_db*`, `outbox*`, `search/mod.rs`,
  `search/federated.rs`, `channels/attachments*`, `channels/unified_manager*`,
  `channels/bridge_client*`, `channels/discord/gateway*`, `channels/discord_passive/client*`,
  and `crates/goat2-host-core/src`.

## Decisions
1. Keep `goat2-host-kit` (Layer 1) as the single host-crate owner of `maintain_sqlite` /
   `maintain_sqlite_with`, and unify Layer 0 `goat2-memory` inside `sqlite_maintain.rs` to
   preserve the 0-violation crate layer DAG (`scripts/check-layers.py --manifests`).
2. Re-export `maintain_sqlite` from `slack/mod.rs` and `search/sqlite.rs` so `slack/outbox.rs`
   and `search/mod.rs` receive the `vacuum_pages > 0` fix without modifying files owned by open PRs.
3. Split the 3 monoliths cleanly while keeping allowlisted `open` functions in their root files:
   - `crates/goat2-host-ports/src/scheduled_tasks/store.rs` -> `store.rs` + `store/{schema,tasks,runs,webhooks,tests}.rs`
   - `crates/goat2-thread-store/src/remote_card_cache.rs` -> `remote_card_cache.rs` + `remote_card_cache/{sql,write,hygiene_tests}.rs`
   - `crates/goat2-host-channels/src/slack/mod.rs` -> `slack/mod.rs` + `slack/types.rs`

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `feat/sqlite-maintenance-unification-and-splits` | Audit E Lane E2 | Unified `maintain_sqlite` + 3 Rust monolith splits | `05598ea3c0dbee3274a641de265c92c5312458d3` + devlog (2026-12-29) |

## Verification Proofs
- `cargo fmt --all -- --check`: pass (0 diffs).
- `python3 scripts/check-layers.py --manifests`: `ok, 80 crates, 0 without a layer, 0 layer violations`.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: `discipline: 0 finding(s)`.
- `cargo clippy --locked --all-targets` (`-D warnings`) across all 8 touched crates: pass (0 warnings).
- `RUST_TEST_THREADS=4 cargo test --locked` across all 8 touched crates: pass (0 failures).
- `pnpm check:ratchets`: pass; `rust-file-lines-over-1000` dropped by 3 (`97 / 118` after rebase onto `2123945b07`).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l`: `0`.
- `crates/goat2-host-core/src` diff: `0` lines.
- Independent C4 pre-PR review (`codex` `anthropic/claude-opus-5-6`, `high`, `runtimeMode: "full-access"`): `APPROVE` (0 P0/P1/P2 findings).
- `NOT RUN:` full workspace test suite outside the 8 touched crates.

## Open Gaps
- Push `feat/sqlite-maintenance-unification-and-splits` and open PR against `goat2` (Stage 1: do not merge).
