# Fleet P3 SQLite remote card cache

## Goal

Build Plane 2, the durable entry-host replica of remote thread cards, within the persistence boundary requested for this lane.

## Baseline and audit

- Observed base `4440a1830d45f3a0c9d6678358f31d956eef3705` on `origin/goat2`. The layer and disk layout in `docs/structure/00_map.md` and `docs/structure/20_data.md` put the existing SQLite card store in `goat2-thread-store`.
- GOAT 1 at `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` scopes remote launcher reads by environment and thread in `packages/client-runtime/src/state/remoteLauncherFamilies.ts:26` and projects environment snapshots in `packages/client-runtime/src/state/threadShell.ts`. The SQLite replica is new. GOAT 2 already has a bounded in-memory deletion fence and authoritative snapshot coverage in `crates/goat2-mesh/src/cards.rs:60` and `crates/goat2-mesh/src/cards.rs:370` at the baseline.

## Decisions

- Export the storage module from `goat2-thread-store` with its existing bundled SQLite and contract dependencies. The caller supplies the dedicated DB path and orders operations across authenticated transport generations.
- Commit a mixed delta and its resume point in one transaction. A standalone tombstone leaves the saved resume point unchanged so replay after restart is safe. A sequenced deletion wins over an upsert at the same sequence.
- Use WAL with FULL synchronous writes. A pruned tombstone raises a persistent replay floor. An ambiguous incremental card below that floor requires an authoritative snapshot.
- Store the authenticated origin as a row key. Completed pages select idle and failed cards. Queued and unrecognized statuses appear in all-card pages and are preserved by eviction.

## Verification

- Observed on native `x86_64-pc-windows-msvc`, implementation `c5d4df0e04c58bf58b1028fd6a9f0d668d747113`.
  - `cargo test --locked -p goat2-thread-store --lib remote_card_cache`: 13 passed, 0 failed. The suite covers 1,000 detach/resume cycles, 2,400 cards with timestamp ties, concurrent writers and readers, failure rollback, WAL recovery after abrupt process exit, tombstone bounds, and protected eviction.
  - `cargo clippy --locked -p goat2-thread-store --lib --tests --no-deps -- -D warnings`: passed.
  - Root `cargo fmt --check` hit Windows error 206. Repeated `cargo fmt --check` with explicit package batches covering all 49 workspace packages, with zero failing batches.
  - `node scripts/check-discipline.ts` with Node 24: 0 findings. `py -3 scripts/check-layers.py --manifests`: 0 layer violations.
- Independent Terra xhigh review found no P0/P1. Its per-machine keyset finding reproduced under bundled SQLite: without explicit index selection the tie seek used only the primary key. The query-plan regression failed on that plan and passes with the intended composite indexes. See `crates/goat2-thread-store/src/remote_card_cache/page.rs:213` at the implementation commit.
- `git merge-tree --write-tree origin/goat2 HEAD` reported no conflicts for base tip `98a2b38791fe272e040cb2a58b6ac4598a444ec6` and the implementation commit.
- NOT RUN: full workspace Rust and release gates, packaged-app/host integration, macOS/Linux builds. The requested lane supplies the standalone store and verifies it on Windows.

## Delivery

Branch `goat2_fleet_p3_sqlite_remote_card_cache`. Hold until after 20261208.1 cut.
