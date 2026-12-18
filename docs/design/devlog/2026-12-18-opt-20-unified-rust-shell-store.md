# Unified Rust shell store & indexed CardIndexes paged search/sort on mobile

## Goal

Eliminate mobile's 3-way SQLite duplication (`goat-client.db` + JS `hot-shell-store` / `shell-cold-index` ~12 ms full-snapshot hashing + `goat2-client-cache`) by unifying mobile shell KV metadata and indexed thread-card persistence inside Rust `goat2-client-cache` and exposing cursor-paged filtered search/sort plus O(machines) summaries over `CardIndexes` and UniFFI.

## Baseline & Audit Evidence

Baseline: `goat/3f76a008` (PR #6371) at `da5b182b` (2026-12-18).

Inferred from reading code at `da5b182b`:

- `apps/mobile/src/persistence/shell-cold-index.ts`: persisted the shell card fleet into columnar chunks inside `hot-shell-store`, running a JS UTF-16 content hash (`shellColdIndexContentHash`) and re-encoding chunks whenever the baseline updated.
- `apps/mobile/src/persistence/hot-shell-store.ts`: owned a separate `expo-sqlite` KV store for shell metadata while `GoatConversationCache` (`crates/goat2-client-cache`) owned a separate Rust SQLite WAL store.
- `apps/mobile/src/state/queries.ts` and `apps/mobile/src/features/threads/threadListV2.ts`: filtered and sorted shell thread cards in JS across the full card list on every query update.
- `crates/goat2-client-cache/src/store.rs`: schema v1 held only `scopes` and `deltas` tables; `crates/goat2-client-core/src/indexes/mod.rs` indexed child-card follows without a paged shell-card query/summary index.

## Decisions

- **Schema v1 -> v2 migration (`crates/goat2-client-cache`)**: Added `kv_entries` (bounded size & optional TTL/versioning, `idx_kv_entries_expires`) and `shell_cards` (8 composite/partial B-tree indexes covering sort order, machine/project filters, `needs_you`, `running`, and `parent_thread_id`), an external-content FTS5 trigram index `shell_cards_fts` (triggers fire only `WHEN old.title IS NOT new.title`), and a materialized `shell_machine_counts` summary table kept consistent in SQL triggers and verified by `verify_consistency`. Migration runs inside `BEGIN IMMEDIATE` and preserves all existing `scopes`/`deltas`; reopening a v2 database checks schema version read-only (zero write lock). All PR #6371 WAL bounds (`journal_size_limit`, `TRUNCATE`, `incremental_vacuum`, `trim_memory()`) stay intact.
- **FTS5 join order**: Changed search queries to `INNER JOIN shell_cards_fts ON shell_cards_fts.rowid = c.rowid WHERE shell_cards_fts MATCH ?` so SQLite drives from the FTS5 virtual table index rather than scanning `idx_shell_cards_archived_order` with a bloom filter (verified via `EXPLAIN QUERY PLAN`).
- **Atomic delta writes & bounded batches**: Identical `put_kv` / `upsert_shell_cards` rows are skipped before writing (0 WAL frames); aggregate card ops are capped at 512 per transaction with full variable-length byte accounting and per-card cancellation checks (`between_ops`).
- **In-memory & FFI parity (`goat2-client-core`, `goat2-client-ffi`, Swift/Kotlin)**: Added `ShellCardIndex` on `CardIndexes` with deterministic `(updated_at_ms DESC, thread_id ASC)` cursor paging, `shell_summary()`, and `shrink_to_fit()` trimming. Exposed the full KV, delta sync, query, and summary APIs over UniFFI and Swift/Kotlin Expo modules with checked timestamp/limit conversions (no Swift `Int64(Double)` / `UInt32` traps).
- **Mobile production wiring & conflict-free seams**:
  - **Active in production**: `apps/mobile/src/connection/runtime.ts` now wires `createLazyLaunchRustShellPersistence` (`apps/mobile/src/connection/rust-shell-persistence.ts`) into `setDefaultGoat2ShellCursorPersistence`, routing mobile shell cold-baseline persistence through Rust delta upserts, injective `(environmentId, nodeId)` tuple machine scoping (`JSON.stringify([environmentId, nodeId])`), read-only generation-checked baseline loading, retirement/global-clear guards, and `AppState` resume/background flush hooks.
  - **Opt-in seams for follow-up slices**: `createRustShellKvAdapter` (`rustShellKvAdapter.ts`, bounded 256 KiB/value L0 cache + `getStringAsync` read-through) and opt-in Rust query/summary hooks in `queries.ts` / `threadListV2.ts` / `hot-shell-store.ts` are implemented and tested behind clean adapters without breaking synchronous `expo-sqlite` callers (`catalog-store.ts`, `cursor-persistence.ts`) or conflicting with sibling stacked PRs (#6372, #6389).

## Active Branches/SHAs

| Branch | Scope | Base -> Tip SHA (date) |
|---|---|---|
| `feat/opt-20-unified-rust-shell-store` | Unified Rust shell store + `CardIndexes` paged query/summary + mobile cold persistence wiring | `da5b182b` (`goat/3f76a008`) -> `7002ff8a` + devlog commit (2026-12-18) |

## Verification Proofs

On commit `7002ff8a` (Linux x86_64, `rustc`/`cargo` 1.95.0, Node v22.24.0, 2026-12-18):

- `cargo fmt --check`: exit 0.
- `cargo test --locked -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi`: exit 0, **343 passed, 0 failed, 0 ignored**:
  - `goat2-client-cache`: 35 passed (including `tests/shell_store.rs`: 5 passed — v1->v2 migration, KV bounds/TTL/pagination, delta upsert 0-WAL no-op & WAL bounds, 10,000-card/100-machine indexed `EXPLAIN QUERY PLAN` + 100% `needs_you` recall + FTS5 + O(machines) summary, and `trim_memory` preservation).
  - `goat2-client-core`: 125 passed (including `tests/shell_card_query.rs`: 1 passed — 10,000-card/100-machine paged query & summary).
  - `goat2-client-ffi`: 183 passed (including `tests/shell_store_ffi.rs`: 1 passed — SQLite/CardIndexes FFI parity; `tests/bindgen.rs`: 1 passed).
- `cargo clippy -p goat2-client-cache -p goat2-client-core -p goat2-client-ffi --all-targets -- -D warnings`: exit 0, 0 warnings.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `python3 scripts/check-layers.py --manifests`: `check-layers: ok, 74 crates, 0 without a layer, 0 layer violations`.
- `bash apps/mobile/modules/goat-pen-rs/scripts/generate-bindings.sh --check`: exit 0 (`Apple FFI dependency check passed`, `check: deterministic`, `staticlib exports 136 conversation cache methods`).
- `node scripts/check-discipline.ts origin/goat/3f76a008 HEAD`: `discipline: 0 finding(s)`.
- `git diff --check`: clean; `git merge-base --is-ancestor origin/goat/3f76a008 HEAD`: exit 0.
- Production `.unwrap()`/`.expect(` audit across new/modified Rust `src/` files: 0 occurrences (only `src/tests.rs`). All touched files < 1,000 lines.
- Node 22 `--experimental-strip-types` harness running all 11 test bodies in `apps/mobile/src/persistence/rustShellStore.test.ts` + end-to-end `rust-shell-persistence.ts` lifecycle probes: 12/12 passed, 0 unhandled rejections.
- Independent review (`codex / gpt-6.3-astra`, `reasoningEffort: "high"`): **APPROVE** on `7002ff8a` after 3 full review rounds + final check (all P0/P1/P2 findings resolved; 11 test bodies + 5 independent lifecycle/isolation probes passed with 0 unhandled rejections).

`NOT RUN:`
- `pnpm -r typecheck` and `pnpm vitest` (no `node_modules` installed on this Linux runner; TS behavior verified via Node 22 `--experimental-strip-types` harness and manual import/signature verification against `packages/client-runtime/src/goat2/shellMethod.ts`).
- Swift smoke test in `generate-bindings.sh --check` and iOS Simulator / Xcode build (Linux host without `swiftc` / macOS SDK).
- Android Gradle build / Kotlin Expo module compilation (Linux host without Android SDK / `kotlinc`).

## Open Gaps

1. Migrate remaining synchronous `hot-shell-store` callers (`catalog-store.ts`, `cursor-persistence.ts`) to async `RustShellKvAdapter` in a dedicated follow-up PR so the legacy JS `expo-sqlite` store can be retired completely.
2. Wire mobile thread-list UI screens to consume the opt-in Rust paged query / `shellSummary` seams in `apps/mobile/src/state/queries.ts` and `apps/mobile/src/features/threads/threadListV2.ts` once sibling mobile UI PRs land.
3. Run iOS Xcode/Swift smoke and Android Gradle compilation in CI or on macOS/Android toolchains before release.
