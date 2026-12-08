# Linked PR fingerprint batching (RL-C4) — 2026-12-08

Base: `origin/goat2` at `025fedd378bb5a1d07f8ce21e608b21ce6a609fb` (re-fetched before the build; unchanged, so no rebase); lane `goat2_forge_rlc4_linked_batch`. T3 reference: `e4cf750abd` (read-only scratch checkout). Spend audit: RL-C3, slice 1.

## Plan

Batch every due linked pull request of every thread per host into one fingerprint call, split by forge host and credential identity (at most ten per request), dedupe the same pull request under the same credential, read a changed or first-seen one once and give the read to every thread that links it. Share recent fingerprints between the watch sweep and the linked refresh without changing either's due times. Keep per-thread due times, error backoff, explicit refresh (one fresh read), closed/merged skip and the rule that nothing failed or cancelled is recorded.

## Audit

- `crates/goat2-host-core/src/core/pr_sync.rs` ran `sync_thread_parts` per due thread, and each called `ForgeHost::refresh_linked_summaries` for that thread alone: one fingerprint request per thread per due pass, and the linked "seen" state was keyed per thread, so the same PR on three threads cost three summary reads.
- `crates/goat2-host-forge/src/forge/pr_writes.rs` (`pull_request_watch_fingerprints`) already split batches by forge host and credential identity (`watch_scope_batches`, partition test in `pr_writes_tests.rs`), but did not dedupe and kept nothing.
- Watch sweep (`core/pr_watch/reads.rs`) groups by PR before credential resolution. This is isolation-safe without a change: `ForgeHost::resolve_credential_source` picks the credential from the forge host alone (the repository only matters for Azure organisations), so every watch of one PR reads under one credential; the fingerprint call now resolves and checks the credential per target before batching or reuse. Documented next to `group_key`.
- Watch tests sweep back to back and expect one request per sweep, so a path may not answer its own due read from its own earlier fetch; it reuses only what the other path fetched.
- GOAT 1: `apps/server/src/orchestration-v2/ThreadPullRequestService.ts:213-215,239-263` (`origin/dev`) groups branch discovery before per-group lookups; it has no linked-PR fingerprint batch.
- T3: links grouped across threads per project + PR and read per host in shared batches (`apps/server/src/orchestration-v2/PullRequestSyncReactor.ts:558-566,821-845`); fingerprints cached per credential, successes only, 15 s (`apps/server/src/pullRequest/PullRequestService.ts:141,3802-3823,4818-4832,4972-4974`); GraphQL batches keyed by credential (`packages/source-control-github/src/server/gitHubGraphQlClient.ts:239-245`, `GitHubPullRequestApi.ts:1941-1946`).

## Build

- `crates/goat2-host-forge/src/forge/watch_fingerprints.rs` (new, moved out of `pr_writes.rs`): resolves each target's credential, dedupes by (credential scope, host, repo, number), keeps a 60 s cache of answers GitHub gave under a credential still current after the request. `pull_request_watch_sweep_fingerprints` (watch) and the linked batch reuse only the other path's entries; the plain call neither reuses nor records. Rate limit, refusal, failed batch, rotated credential or a dropped future store nothing.
- `crates/goat2-host-forge/src/forge/linked_refresh.rs`: `refresh_linked_batch(Vec<LinkedRefreshRequest>)`; `refresh_linked_summaries` is a batch of one. Seen state keyed by credential scope + PR; one summary read per unique (credential, PR), fresh when explicit or first/changed fingerprint; the read fans out to every thread; a thread whose copy differs from an unchanged-fingerprint read gets it without a request.
- `crates/goat2-host-core/src/core/pr_sync.rs` + `pr_sync/linked.rs` (new): `run_batch` runs discovery per thread (bounded as before), then one `sync_linked` for every due thread; per-thread results, backoff and cadence resets unchanged. `sync_thread_now` uses the same path for one thread.

## Check

Red first (before the implementation; forge tests against a per-thread `refresh_linked_batch` stand-in, host tests against the base `pr_sync.rs`/`reads.rs`):

```
RUST_TEST_THREADS=4 cargo test -p goat2-host-forge --lib linked_batch_tests   -> 0 passed; 7 failed
  duplicate_linked_prs_share_one_fingerprint_and_summary_read_across_threads: left (3, 3) right (1, 1)
  ten_due_prs_on_ten_threads_cost_one_fingerprint_request_and_fifteen_cost_two: left [1,1,1,1,1,1,1,1,1,1] right [10]
  a_changed_fingerprint_reads_one_summary_per_unique_pr_for_every_thread: left [1,1,1,1,1,1] right [3]
  the_watch_sweep_and_linked_refreshes_share_a_fingerprint_from_the_last_minute: left [1, 1] right [1]
  another_credential_never_reuses_a_fingerprint_or_a_summary: left ([1, 1], 2) right ([1], 1)
  an_explicit_refresh_forces_one_fresh_read_for_every_thread_of_the_pr: left 3 right 1
  a_rate_limit_a_refusal_or_a_cancelled_refresh_keeps_the_prior_state: left 2 right 1 (first-sight reads per thread)
RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib -- pr_sync_sweep_asks_ten pr_watch_sweep_reuses -> 0 passed; 2 failed
  pr_sync_sweep_asks_ten_threads_linked_prs_in_one_fingerprint_request: left [1,1,1,1,1,1,1,1,1,1] right [10]
  pr_watch_sweep_reuses_the_fingerprint_a_linked_refresh_just_fetched: fingerprints not empty (watch_batch_tests.rs:455)
```

Changed existing expectation: `each_thread_learns_a_merge_even_after_another_thread_read_it` now expects 1 forge read for two threads (was 2): the second thread gets the first thread's read.

Green (Mac Studio, 1-min load 4-10 throughout, disk-preflight 405 GB free):

- `cargo fmt --all --check`: clean
- `cargo clippy -p goat2-host-core -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`: clean
- `cargo check -p goat2-host-core -p goat2-host --tests`: ok
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_sync`: 10 passed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_watch`: 42 passed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: 460 passed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring`: 81 passed; `--test pr_card_state`: 7 passed
- `pnpm -r typecheck`: ok; `pnpm check:ratchets`: ok (no new Rust file over 1000 lines; `pr_writes.rs` shrank 1603 -> 1481)

Request counts (fake forge, per host):

| Case | Before | After |
|---|---|---|
| 10 threads, 10 distinct due PRs | 10 fingerprint requests | 1 |
| 15 threads, 15 distinct due PRs | 15 | 2 (10 + 5) |
| 3 threads, 1 PR that changed | 3 fingerprint + 3 summary | 1 + 1 |
| unchanged fingerprint | 0 summary | 0 summary |
| watch sweep within 60 s of a linked refresh (same PR, credential) | 1 extra fingerprint | 0 |
| explicit refresh, 3 threads on 1 PR | 3 fresh reads | 1 |

Owner fleet estimate (RL-C3 model: 11 hosts x 10 linked threads, idle 15-minute cadence, threads read in the same sweep stay aligned): about 440 -> 44 linked fingerprint requests/hour. A 10-item request may cost more than one GraphQL point (nested connections per item), so points saved are not yet measured.

NOT RUN: live GitHub request or `rateLimit.cost` measurement (owner budget exhausted; no GraphQL via CLI); load/flake proof (no new fake-child deadline test; the cancellation test uses a never-answering in-process future and a 200 ms timeout, deterministic); helper TS suites and `scripts/v1-lift.py --check` (no helper change); contracts bless (no contract change); post-merge Windows/Linux run; independent review.

## Done

Pushed for review. Needs independent review: credential-scoped sharing (`watch_fingerprints.rs` cache key, reuse rule, re-verification) and cancellation/refusal handling in `refresh_linked_batch` (nothing recorded before a successful read).
