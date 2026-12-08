# Linked PR fingerprint batching (RL-C4) — 2026-12-08

Base: `origin/goat2` at `025fedd378bb5a1d07f8ce21e608b21ce6a609fb` for the first build, rebased for the round 1 fixes onto `2e2edab9d3` (see below); lane `goat2_forge_rlc4_linked_batch`. T3 reference: `e4cf750abd` (read-only scratch checkout). Spend audit: RL-C3, slice 1.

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

## Round 1 review fixes (2026-12-08)

Rebased onto `origin/goat2` `0bc43f74b5` first. One conflict: #4571 (`d51fd85fc3`) changed the per-thread linked refresh in `pr_sync.rs` so a link stored with a folder not on this host reads through `credential_context_cwd`; the batched path in `core/pr_sync/linked.rs` now does the same.

- **P1-a (credential binding).** `scoped_watch_fingerprints` now returns each target's resolved credential (scope key, source, identity) together with its fingerprint (`ScopedFingerprint`, `ResolvedCredential`). The shared summary read in `linked_refresh.rs` (`linked_summary`) runs under that credential only: it checks the source still selects the fingerprint's identity, then reads through a `Pinned` source whose snapshot fails under any other identity. A switch before or during the read fails it with `Precondition("Forge credential changed.")`; nothing is recorded or handed to the threads, and the next pass reads under the credential now selected. Reads without a resolved credential (other forges, no login) go through `pull_request_get` as before.
- **P1-b (per-group rate limit).** A rate limit marks only that credential's targets (`rate_limited`) and skips its remaining batches in the same call; other forge hosts and credentials are still asked. The linked batch answers `RateLimited` for the limited group's pull requests and reads nothing for them; the others refresh normally. The two public watch wrappers still return `Err(RateLimited)` when any credential was limited, because the watch sweep pauses host-wide on it (`core/pr_watch/reads.rs`, unchanged). The other credentials' answers are cached for the linked refresh, so the extra requests are not lost. T3 reference: `PullRequestSyncReactor.ts:821-850` @ e4cf750abd groups by host pause key and pauses only that host.
- **P2 (checkout fallback).** A shared read keeps the distinct checkouts of every thread sharing it, in request order. It moves to the next checkout only after a failure that can come from the checkout (`InvalidRequest`, `Unavailable`, `Failed`), and tries each checkout at most once. A thread whose own checkout failed gets that error. The others get the summary, or the error that ended the read. A rate limit, `NotFound`, refusal or changed credential stops the read without trying other checkouts. GOAT 1 reads each watch from its own checkout (`PullRequestWatchReactor.ts:145-147` @ origin/dev).
- **Reactor note.** The discovery-invalidation branch of `pr_sync::run_loop` awaited `run_batch` inline before this lane (same line on base). It must stay inline because it updates the loop's own backoff. It is bounded: only the threads of one checkout folder, one discovery per branch group (four at a time), one linked batch, and a timeout on every helper request. A comment next to the branch says so; the code is unchanged.
- **Test fake.** `CountingForge` ran `DispatchFence::run` synchronously inside `dispatch_*`. The service dispatches under the credential store lock, so with a store-backed credential the fake deadlocked (found when the new two-credential test hung). The fence now runs inside the returned future, where the helper runs it. The fake also tags reads by account, records each read's checkout, fails reads from a missing folder, rate-limits per account, and has a hook that runs while a fingerprint request is in flight.

Red first (new `linked_batch_review_tests.rs`, before the fix):

```
RUST_TEST_THREADS=4 cargo test -p goat2-host-forge --lib linked_batch_review_tests -> 0 passed; 4 failed
  a_credential_switch_while_the_fingerprint_call_is_in_flight_never_crosses_scopes:
    acct-b's read never answers threads asked under acct-a: [[Read(Ok(.. title: "PR 6 @acct-b" ..))], [Read(Ok(.. "PR 6 @acct-b" ..))]]
  a_credential_switch_after_the_fingerprint_answered_never_crosses_scopes:
    acct-b's read never answers threads asked under acct-a: [[Read(Ok(.. "PR 6 @acct-b" ..))], [Read(Ok(.. "PR 6 @acct-b" ..))]]
  a_rate_limit_fails_only_its_own_credential_group:
    left:  [["limited", "limited"], ["limited", "limited"], ["limited", "limited"]]
    right: [["read", "read"], ["limited", "limited"], ["read", "limited"]]
  a_failed_checkout_retries_the_shared_read_on_a_sibling_checkout:
    the thread with a usable checkout gets the summary: [[Read(Err(Failed("pull request read failed")))], [Read(Err(Failed("pull request read failed")))]]
```

Green: all 4 pass, along with the 14 existing linked tests (`--lib linked_`: 18 passed).

Gates on the final head (base `origin/goat2` `2e2edab9d3`, Mac Studio, 1-min load 4-10, disk-preflight 536 GB free; the same set passed on the earlier bases `0bc43f74b5` and `aabf642010` before each rebase):

- `cargo fmt --all --check`: clean
- `cargo clippy -p goat2-host-core -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`: clean
- `cargo check -p goat2-host-core -p goat2-host --tests`: ok
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_sync`: 10 passed; `--lib pr_watch`: 42 passed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: 465 passed (461 + the 4 new). One earlier full run under load had 2 `vcs_broadcaster` file-watcher timeouts; those 9 tests passed alone, and every later full run passed.
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring`: 81 passed; `--test pr_card_state`: 7 passed
- `pnpm -r typecheck`: ok; `pnpm check:ratchets`: ok
- `target/debug/deps/*.dSYM`: 0

NOT RUN: live GitHub requests (owner budget; no GraphQL via CLI); a test of the watch sweep with mixed credentials where one is rate-limited (its wrappers still return `RateLimited` and the sweep still pauses host-wide, unchanged); load/flake proof (no fake-child deadline test added; the new tests use in-process fakes and a 10 s bound); post-merge Windows/Linux run; round-2 review.

## Round 1 done

Round 1 fixed and pushed, rebased on `origin/goat2` `2e2edab9d3`. For a round 2: the pinned read and its error mapping (`linked_summary`, `Pinned`), per-credential rate-limit marking in `scoped_watch_fingerprints`, and which failures count as the checkout's own (`checkout_failure`).

## Round 2 review fix (2026-12-09)

Rebased onto `origin/goat2` `655a8e7ade` first. One conflict: RL-C1 (#4591, `7f9258781a`) added `spend_host` beside the `linked_refresh` re-export in `crates/goat2-host-forge/src/forge/host.rs`; both kept.

- **P1 (credential selection).** The host picks one of several stored credentials for an origin (`CredentialStore::find_for_origin` takes the first active record by file name), so adding or reconnecting a record can move the selection while the old credential stays valid. The round-1 checks compared the old credential's own source, which still snapshots fine, so a batch could read and hand out the old account's summary after the host already selected the new account. Each step now resolves the selection again as a fresh request would (`ForgeHost::selected_identity`: `resolve_credential_source` for the forge host and repository, then its snapshot) and compares the full identity (provider, origin, account, token fingerprint, credential id and generation) with the one the fingerprint was resolved under (`Selection`, once per forge host and repository per step, in `watch_fingerprints.rs`). The steps are: before a fingerprint request is sent, before its answer is cached or returned, before the summary read, after a failed read, and once in a hand-out step after every read of the batch, before anything is recorded in `linked_seen` or handed to threads, answers from memory (`Plan::Known`, which now carries its identity) included. A pull request whose credential is no longer selected gets `Precondition("Forge credential changed.")`; nothing is recorded for it, and the next pass reads under the credential now selected. `Pinned` stays: it still refuses a rotated or revoked credential at dispatch.
- **Test fake.** `CountingForge` now counts a request, tags its account and runs its hooks (`on_fingerprints`, new `on_read`) inside the returned future after `DispatchFence::run`, where the helper starts its request. A switch from a hook therefore happens while a request that passed its fence is in flight.
- **Cost.** A re-resolution costs what `pr_write_context` already costs per target: a credential store lookup, or for the gh login a `gh auth token` read. It runs once per forge host and repository per step, not per pull request.

Red first (new `linked_batch_selection_tests.rs`: two active stored credentials for `https://github.com`; the record that sorts first starts signed out and is reconnected mid-batch, so the selection moves without rotating or removing the old record):

```
RUST_TEST_THREADS=4 cargo test -p goat2-host-forge --lib linked_ -> 18 passed; 3 failed
  a_selection_switch_while_the_fingerprint_request_runs_reads_nothing_under_the_old_credential:
    [[Read(Ok(.. title: "PR 6 @<old account>" ..))], [Read(Ok(.. "PR 6 @<old account>" ..))]]
  a_selection_switch_while_the_summary_read_runs_records_and_hands_out_nothing:
    [[Read(Ok(.. "PR 6 @<old account>" ..))], [Read(Ok(.. "PR 6 @<old account>" ..))]]
  a_selection_switch_before_a_known_read_is_handed_out_fails_it:
    [[Read(Ok(.. "PR 6 @<old account>" ..)), ..], ..]
```

(The account names are acct-x/acct-y in whichever order the random record ids sort.) Green: `--lib linked_` 21 passed. The 18 existing linked tests passed with the fake's fence moved, before and after the fix.

Gates on the final head (base `origin/goat2` `655a8e7ade`, Mac Studio, 1-min load 4-11, disk-preflight 532 GB free):

- `cargo fmt --all --check`: clean
- `cargo clippy -p goat2-host-core -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`: clean
- `cargo check -p goat2-host-core -p goat2-host --tests`: ok
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-core --lib pr_sync`: 10 passed; `--lib pr_watch`: 42 passed
- `RUST_TEST_THREADS=4 cargo test -p goat2-host-forge`: 477 passed (includes the 3 new tests and RL-C1's tests from the new base)
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test forge_wiring`: 81 passed; `--test pr_card_state`: 7 passed
- `pnpm -r typecheck`: ok; `pnpm check:ratchets`: ok
- `target/debug/deps/*.dSYM`: 0

NOT RUN: live GitHub requests (owner budget; no GraphQL via CLI); load/flake proof (no fake-child deadline test; the new tests use in-process fakes and a 10 s bound); post-merge Windows/Linux run; round-3 review. A switch that lands after the hand-out step's check but before the caller stores the answer is not caught; that is the same as a switch right after the hand-out.

Follow-up (out of scope here): the watch sweep still pauses host-wide when one credential hits a rate limit (`core/pr_watch/reads.rs`); the per-credential rate-limit answers from `scoped_watch_fingerprints` would let it pause only that credential's group.
