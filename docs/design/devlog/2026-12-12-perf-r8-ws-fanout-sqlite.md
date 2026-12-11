# Perf-R8: WebSocket fanout serialized once, artifact list on an index

## Goal

A host with many connected clients (desktop, web, phone, peers) serializes each broadcast thread line,
started item and changed card once instead of once per subscription, with the same bytes on the wire.
The artifact list reads an index in order instead of scanning and sorting the whole table on every
page. `crates/goat2-host-core` is not changed.

## Baseline & Audit Evidence

Baseline: `origin/goat2` at `5f0bf3c5672` (2026-12-12).

WebSocket fanout (read in code):

- `crates/goat2-host-ws/src/ws/thread_feed.rs`: every thread subscription took the broadcast
  `ThreadLive::Line(Arc<LogLine>)`, deep-cloned the line into a `HostFrame::ThreadEvent` and
  serialized it; `ThreadLive::ItemStarted` likewise serialized `item_started` per subscription.
- `crates/goat2-host-ws/src/ws/cards_feed.rs`: every cards subscription served
  `CardUpdate::Changed(Arc<ThreadCard>)` (`WsHost::serve_card`, host-core) and serialized its own
  `card_changed`.
- The frames of N subscriptions differ only in `subId`, which every one of these frames carries
  right after `type` (`machine` is absent for this host;
  `crates/goat2-contracts/src/subscribe/host_frame_cards_threads.rs`).
- The inbox feed already shares its `items` JSON across subscriptions (`feeds_inbox.rs` `InboxWires`).
- `host_status` is computed per subscription from host state at low rate and was left as it is.

SQLite (observed with `EXPLAIN QUERY PLAN` on the artifact schema v4, sqlite 3.45):

- `ArtifactStore::list`
  (`crates/goat2-host-store/src/artifacts/store_read.rs`) used
  `(?1 IS NULL OR thread_id = ?1) AND ... ORDER BY created_at_ms DESC, artifact_id DESC`:
  `SCAN artifacts` + `USE TEMP B-TREE FOR ORDER BY` for every filter combination, evaluating the
  two per-row version-count subqueries for every row before the sort.
- Every other statement in `goat2-host-store` is a primary-key or index lookup, or runs on tiny
  tables at recovery (`pending_blob_writes`).
- Reader connections are pooled (`ArtifactStore::reader`) but statements were prepared on every
  call (`prepare`, `query_row` with a `format!`ed SQL string).
- Thread, memory, usage and event stores live outside `goat2-host-store` (`goat2-thread-store` and
  others) and were out of this slice's scope.

## Decisions

- Shared frames (`crates/goat2-host-ws/src/ws/fanout.rs`): the first subscription to send a value
  serializes the frame with an empty `subId`; `FanoutWires` keeps it under the value's `Arc`
  address (held as `Weak`, so the address is never reused while the entry lives), bounded to 256
  frames and 16 MiB (a kept card counted twice: frame text and card), oldest out first; a frame
  over the host frame cap is never kept (it goes out as its C5-28 refusal anyway). Every subscription queues `Body::Shared { text, at, sub }`
  and the socket writer joins the pieces (`Outgoing::into_text`), so byte counting, the queue cap,
  burst rules, retired subscriptions and the C5-28 over-cap refusal are unchanged. A frame whose
  `subId` is not right after its type is never shared.
- One process-wide cache (`FANOUT`) serves the UI, phone and peer routers: the keys are the host's
  own broadcast allocations, so no plumbing through the routers was needed.
- Cards: `serve_card` (host-core) still runs per subscription; the shared frame is used only when
  the served card equals the card it was built from (`ThreadCard: Eq`), so a subscription served
  different host-derived state (unread, fenced) sends its own frame.
- Broadcast `Arc`s are never taken with `get_mut`/`make_mut` by their producers;
  `Arc::unwrap_or_clone` (`mcp/remote_dispatch/completion.rs`) only checks the strong count, so a
  `Weak` key changes no producer behaviour.
- Artifact list: SQL built from the set filters only, the cursor as
  `(created_at_ms, artifact_id) < (?, ?)` (same rows: both columns NOT NULL), and four indexes
  `idx_artifacts_created`, `idx_artifacts_thread_created`, `idx_artifacts_project_created`,
  `idx_artifacts_kind_created` (the last added after review P2, so a rare kind does not walk the
  time index) created
  with `IF NOT EXISTS` at open, outside the versioned schema: `ARTIFACT_SCHEMA_VERSION` stays 4, so
  an older build still opens the database. `idx_artifacts_thread` stays (now a prefix of the
  thread composite; dropping it is a follow-up option, not needed).
- `prepare_cached` (cache capacity 64 per connection) for the list, `load_artifact`,
  `load_version(s)`, the ledger lookup and the KV version check.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_perf-r8-ws-fanout-sqlite` | Perf-R8 lane | host-ws fanout, host-store list | see PR (2026-12-12) |

## Verification Proofs

Benchmarks (release, Linux lane machine, observed 2026-12-12 on the branch head; both arms in one run):

`cargo test --release -p goat2-host-ws --lib fanout_bench -- --ignored --nocapture`
(16 subscribers x 1,000 frames, queued and written as the socket writer does; the two arms are
asserted byte-identical over all 16,000 frames; allocations counted on the bench thread):

| Frame | Before | After | Time | Allocations | Bytes allocated |
|---|---|---|---|---|---|
| `thread_event` (1.5 KB lines) | 31.99 ms, 336,771 allocs, 179.2 MB | 9.75 ms, 70,779 allocs, 50.3 MB | 3.28x | 4.76x | 3.56x |
| `card_changed` (per-subscription card clone in both arms) | 17.61 ms, 272,771 allocs, 76.1 MB | 9.70 ms, 225,779 allocs, 22.5 MB | 1.81x | 1.21x | 3.38x |
| `item_started` | 7.53 ms, 64,771 allocs, 16.5 MB | 4.96 ms, 54,779 allocs, 12.3 MB | 1.52x | 1.18x | 1.34x |

(A first run on `ebceecbad3`, before the review fixes: 2.80x / 1.62x / 1.49x time, the same
allocation counts.)

`cargo test --release -p goat2-host-store --lib list_bench -- --ignored --nocapture`
(10,000 artifacts, 50 threads, 10 projects, 100 per page, median; "before" is the same benchmark
on the baseline store code):

| Query | Before (us) | After (us) | Speedup |
|---|---|---|---|
| first page, no filter | 12,232.2 | 157.8 | 78x |
| first page, thread | 572.2 | 164.2 | 3.5x |
| first page, project | 1,776.8 | 161.7 | 11x |
| first page, kind | 4,381.4 | 160.3 | 27x |
| first page, project + kind | 1,009.1 | 280.4 | 3.6x |
| every page, no filter (100 pages) | 629,489.6 | 16,755.4 | 38x |
| every page, thread (2 pages) | 1,040.1 | 368.8 | 2.8x |

Without `ANALYZE` statistics SQLite picks the kind index for project + kind (197.1 us with only the
project index on `ebceecbad3`); still no sort step and 3.6x the baseline.

Tests and gates (observed on the branch head):

- `cargo test -p goat2-host-ws -p goat2-host-store` -> host-store 83 passed, host-ws 344 + 3 passed,
  0 failed. New: `ws::fanout_tests` (byte identity for escaped subIds, one build per value across
  16 concurrent senders, a card served differently, cache bounds, over-cap refusal identical to the
  old path and never kept) and `artifacts::list_bench_tests` (every filter combination, a kind with
  no rows included, pages through exactly the
  reference-sorted artifacts, passed on the baseline code too; every list SQL searches an
  `idx_artifacts_*` index with no TEMP B-TREE).
- `cargo test -p goat2-host ws` (the facade's ws tests over the real host, on `ebceecbad3`) -> 89
  passed, 0 failed.
- `cargo clippy --all-targets -p goat2-host-ws -p goat2-host-store -- -D warnings` -> clean.
- `cargo fmt --all --check`, `python3 scripts/check-layers.py --manifests`, `pnpm check:ratchets`,
  `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass.
- Independent review (Codex `gpt-6.1-terra`, high) of `ebceecbad3`: APPROVE, no P0/P1. Its two
  P2s (an oversized frame and a kept card's bytes in the cache; no index for kind-only lists) are
  fixed on the branch head.
- NOT RUN: macOS and Windows runs of these suites (CI covers Linux; the change has no
  platform-specific code); full `cargo test --workspace`.

## Open Gaps

- GOAT v1 (`apps/server/src/ws.ts`, reviewer's note) negotiates compact/deduplicated live wire
  transforms; this slice only shares serialization and keeps the wire format unchanged.
- `cards_changed` batches (push/1 coalescing) and replay bursts are still serialized per
  subscription; they differ per client cursor and were left out.
- `serve_card` itself (host-core) still runs per subscription; sharing it would change host-core.
- Thread, memory and usage SQLite stores outside `goat2-host-store` were not audited in this slice.
