# ci:full goat2-host integration failures after #6079

## Goal

`ci:full` run 49497482905 on `goat2` `09aa59ea84` failed two `goat2-host` integration tests. Find
each exact cause, fix it without weakening #6079's follow-up coalescing, and prove both stable
under CPU load.

## thread_search_scopes: a_thread_scope_returns_several_hits_with_their_neighbours

Deterministic since #6079 (failed on the first local run). The test's `index_all` waited only for
`active_run_id` to clear. A queued start has no active run yet, so the helper returned at once and
the three follow-ups reached the queue while the first message's start still waited. #6079 now
runs a person's adjacent follow-ups in one run, so the fake engine answered "a filler message" and
"the gannet count is 42" with one echo, and the test's expected echo "fake reply: the gannet count is
42" never existed. The host behaves as #6079 intends; the helper's notion of idle was wrong.

Fix (`crates/goat2-host/tests/thread_search_scopes.rs`): `index_all` also waits while the card
status is `queued` or `running`. `needs_you` (a root after its worker reported) is a resting state,
so it counts as done. The deadline message now names each thread's status.

## pr_card_state: host_status_pr_refreshes_discovery_watch_toggle_unlink_and_auto_settle_on_merge

A timing race, not caused by #6079 (#6079 touches no pr_sync, pr_watch or forge code). Idle: 10/10
passed. Under load (4-6 parallel copies, `RUST_TEST_THREADS=4`): 2/40, 6/40, 7/60 failed.

Temporary prints in `try_settle_thread`, the watch stop and `refresh_linked_batch` showed: at the
watch stop the thread was idle, no watch remained, and the stored link was still `Open` with no
`mergedAt`, so `resolve_auto_settlement_at_with_prs` correctly returned none. The step-6
`sync_thread_prs(refresh)` linked refresh had read `Open` from the forge summary cache: the mock
backend offers no fingerprint (`WatchFingerprintRead::NotOffered`), so the automatic refresh reads
through the 60 s summary cache. The card-change PR sync runs in the background; when load delays
its read past the watch start's `invalidate_pr`, it caches the open summary, and the simulated
merge stays invisible. On GitHub a merge changes the fingerprint and forces a read past the cache,
so production does not depend on this ordering.

Fix (`crates/goat2-host/tests/pr_card_state.rs`): the simulated merge drops the PR's cached summary
as a fingerprint change would, and the test now asserts the sync stored `Merged` before it checks
settlement, so a future failure points at the sync instead of the watch stop.

## Verification (lidge, Linux, under parallel load)

- `thread_search_scopes` binary, 60 runs, 6 parallel copies: 60/60 ok.
- `pr_card_state host_status_pr_refreshes...`, 120 runs, 6 parallel copies: 120/120 ok (before: 2-7
  per 40-60).
- `RUST_TEST_THREADS=4 cargo test -p goat2-host --test thread_search_scopes --test pr_card_state
  --test core_behaviour`: 3, 7 and 359 passed, 0 failed.
- `cargo clippy -p goat2-host -p goat2-host-core --all-targets -- -D warnings`: clean.
- `cargo fmt --check`: clean.
