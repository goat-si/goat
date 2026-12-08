# PRW-QUOTA: pull request watch reads fit the shared GitHub quota

Lane PRW-QUOTA, base `origin/goat2` `183d04a2d7`. Builds on lane GH's GH-31 WIP (`54b1d3772c`, cherry-picked
with its authorship): the helper op `pr.watch_fingerprints` and the credential-scoped batching in
`crates/goat2-host-forge/src/forge/pr_writes.rs`. See [2026-12-08-forge-watch-batches.md](./2026-12-08-forge-watch-batches.md)
for GH's part; its "skip at most four polls" planner is replaced by the plan below.

## Problem

Every machine and lane shares one GitHub account (GraphQL 5,000 points an hour), and the helper refuses
background reads once a bucket is under 10% until its reset (`GitHubQuota` reserve, kept). The host's watch
sweep (`crates/goat2-host-core/src/core/pr_watch.rs`, every 120 s) read every watch row in turn with a full
detail read, a full activity read and a capabilities read, changed or not, and a PR watched by several threads
was read once per thread.

## Change

- Helper: `pr.watch_fingerprints` answers `{status, remarks}` digests per PR from one aliased GraphQL request
  (up to ten PRs), with the GOAT 1 / v1 `PullRequestWatchFingerprint` fields: status = state, mergeable,
  merge state, draft, head, check-run and status-context counts by state, merge-queue removals (github.com);
  remarks = comment, review and review-thread counts plus newest edits. A quota refusal or rate limit answers
  `rate_limited` with its retry time; a malformed alias answers `null`.
- Host forge: `pull_request_watch_fingerprints` keeps GH's per-credential batches and re-checks, scopes both
  digests to the credential, answers `NotOffered` for other forges and `Missing` for a GitHub PR without an
  answer, and fails the whole call on a rate limit.
- Host core: `pr_watch/reads.rs` groups watches per PR, asks one fingerprint batch per sweep, and plans
  reads as v1 `planRead`: first read or new watcher reads both; with a fingerprint, detail only when status
  changed, a checks deadline is due, or the last checks were incomplete, and activity only when remarks changed
  or 30 minutes passed; GitHub without an answer reads a quiet PR every 10 minutes (running ones every sweep);
  forges without fingerprints read every sweep as before. At most four PRs are read at once; a rate limit stops
  the sweep and pauses later sweeps until the reset. One approvals read serves every watch of the PR. Last-read
  state lives in memory, so a quiet sweep writes nothing; the first sweep after a restart reads each PR once.
- Unchanged: `apply`, batched delivery, exactly-once ids, the 10 comment-only rule, approvals semantics, the
  8-failure stop and backoff.

Deviation from v1, on the owner's brief: v1 also rereads a GitHub PR every sweep while its checks run
(`inFlight` without `coversDetail`). Here the check counts by state in the status digest carry that; only
incomplete check data (none or placeholders) forces a reread.

## Cost for 10 watched PRs (one thread each, 30 sweeps an hour)

| | before | after, quiet PRs |
|---|---|---|
| fingerprint requests | 0 | 30 (one per sweep) |
| detail reads | 300 | 20 (30-minute activity reread) |
| activity reads | 300 | 20 |
| capabilities reads | up to 300 | at most 20, only with a detail read |
| total host forge reads | 600-900 | about 70-90 |

Three threads per PR multiplied "before" by three; "after" stays the same. A change costs one detail read
(status) or one detail plus one activity read (remarks), shared by every watcher.

## Verification

Red first: `watchers_of_one_unchanged_pr_cost_one_fingerprint_request_per_sweep` on the base sweep failed with
`Counts { fingerprints: [], detail: 30, activity: 30, capabilities: 30 }` (3 threads, 1 PR, 10 sweeps).

After: the same test makes 10 fingerprint requests, 1 detail read and 1 activity read. Final run on the head rebased onto
`e4045062b2`: `cargo fmt --check` ok; `cargo test -p goat2-host-forge --lib watch_batch` 3 passed;
`cargo test -p goat2-host-core --lib pr_watch` 40 passed (6 new read-count tests, hold tests, watch unit tests);
`cargo clippy -p goat2-host-forge -p goat2-host-core --all-targets -- -D warnings` ok;
`cargo test -p goat2-host --test pr_card_state` 5 passed; `pnpm --dir apps/forge-helper test` 191 + 262 tests, 0 failed
(1 macOS-only skip); `pnpm -r typecheck` ok; `pnpm check:ratchets` ok; `node scripts/check-discipline.ts origin/goat2 HEAD`
0 findings.

Review: Codex gpt-6.1-terra xhigh, one round, no P0/P1. Fixed P2: a failed shared read counts only against watches
that were due. Open P2 (fix forward): a missing capabilities answer is retried with the next detail read (a change
or the 30-minute reread), not every 2 minutes.

NOT RUN: `cargo test --workspace`, full CI lanes, a live run against github.com (the query is checked against
fixtures and the vendored v1 query shape).
