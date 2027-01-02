# 2027-01-02 — Local Activity Stats (`goat2 stats`) & Per-Turn SQLite Token Telemetry (`L1-P2-07`)

## Scope & Architecture

- **Pure analytics core (`crates/goat2-usage/src/activity_stats.rs`)**:
  - Kept `goat2-usage` strictly Layer 0 (`serde` + `serde_json` only, zero I/O or system clock access).
  - Implemented `LocalDate` (reusing Hinnant civil math in `crates/goat2-usage/src/time.rs`), trailing local calendar heatmap (`ActivityHeatmap`, levels `0..=4`), ISO-Monday weekly streaks across month/year/leap boundaries (`ActivityStreaks` with `YYYY-Www` keys and single-period grace anchor), 24-hour + 4-period peak-hour rhythm (`PeakHourRhythm`), exact `u128` Hamilton (largest-remainder) percentage shares strictly summing to `100%` with deterministic tie-breaks (`hamilton_shares`), epoch+timezone-invalidated warm cache (`ActivityStatsWarmCache`), and deterministic chronological per-turn `promptTokens` ordering/dedup (`normalize_turn_telemetry`, `summarize_turn_telemetry`).
- **WAL-safe SQLite per-turn telemetry reader (`crates/goat2-host-cli/src/cli/domains/stats_telemetry.rs`)**:
  - Opens SQLite databases in live read-only WAL mode (`SQLITE_OPEN_READ_ONLY | SQLITE_OPEN_NO_MUTEX | SQLITE_OPEN_NOFOLLOW`, canonicalized parent, symlink rejection on DB/`-wal`/`-shm`, `busy_timeout(5s)`, `PRAGMA temp_store = MEMORY`, single `BEGIN` snapshot, never `immutable=1`, zero WAL write pragmas).
  - Supports dedicated per-turn tables (`turn_telemetry` / `turns` with `prompt_tokens` / `promptTokens`) and GOAT 2's usage ledger `events` table (excluding `archived-rollup` hourly aggregates, checking `PRAGMA user_version`).
  - Queries newest-first (`(ts IS NULL) ASC, ts DESC, ... LIMIT max_rows + 1`) so row caps retain the newest turns with `truncated: true`, then normalizes chronologically ascending with deterministic multi-key tie guards.
- **`goat2 stats` offline CLI subcommand (`crates/goat2-host-cli/src/cli/domains/stats_cmd.rs`)**:
  - Wired into `crates/goat2-host-cli/src/cli/{args.rs,client.rs,mod.rs,output.rs,domains/mod.rs}`.
  - Reads `cards.sqlite` in WAL-safe read-only mode (never taking `store.lock`, falling back to `threads/*/card.json`) and decodes full per-thread activity across active `goat.jsonl` and sealed `goat.<first>-<last>.jsonl.zst` segments via `goat2_thread_store::read_copied_log`.
  - Persists epoch+timezone-invalidated warm cache atomically at `<data_dir>/cache/activity-stats-cache.json` (`cache` is recognized by `uninstall --purge-data`) using `write_file_atomic_private_create_dirs`.
- **Disjointness**: Zero edits to `crates/goat2-engine-acp/`, `crates/goat2-host-core/`, or `apps/web/`.

## Independent Review (`anthropic/claude-opus-5-6`)

- **Round 1 (`b3ae9bc3f4`)**: `REQUEST_CHANGES` (2 P1s: ascending `LIMIT` dropping newest telemetry rows above cap; card-only timestamp collapsing multi-day thread activity; plus P2s for `archived-rollup`, tz cache key, uninstall cache path, and time-range labels).
- **Round 2 (`062c9151d6`)**: `REQUEST_CHANGES` (P1-1 and all P2s fixed; P1-2 still open because ad-hoc JSONL reader expected nested `event` instead of flattened `LogLine` and skipped sealed `.jsonl.zst` segments).
- **Round 3 (`d2623e8143`)**: `APPROVE` (0 P0/P1 findings; fixed 1 recommended P2 flake in `stats_cmd_tests.rs` where `r1` at hour 9 could tie with wall-clock `r4` during 09:00–09:59 UTC).

## Verification

- `cargo test -p goat2-usage`: 27 passed, 0 failed.
- `cargo test -p goat2-host-cli`: 247 passed, 0 failed (including live uncheckpointed WAL reads, row-cap newest retention, multi-day `Store::compact_cold_thread` sealed zstd segment history, warm cache epoch/timezone invalidation, and `store.lock` concurrency).
- `cargo clippy -p goat2-usage -p goat2-host-cli --all-targets -- -D warnings`: 0 warnings.
- `cargo fmt --check`: exit 0.
- `python3 scripts/check-layers.py --manifests`: 80 crates, 0 without a layer, 0 violations.
- `pnpm check:ratchets`: exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `ls target/debug/deps/*.dSYM | wc -l`: 0.
- `NOT RUN`: full workspace `cargo test --workspace` and Windows/Linux host runs (covered by GitHub Stage 1 CI on PR head).
