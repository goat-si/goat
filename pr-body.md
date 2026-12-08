## Summary

GOAT keeps answering "forge rate limit reached" because every machine and lane shares one GitHub account (GraphQL: 5,000 points an hour), and the helper refuses background reads once a bucket drops under 10% until its reset. The host's pull request watch was the largest GOAT-side spender. Every 2 minutes it read every watch row in full (detail, activity and capabilities), changed or not, and a PR watched by several threads was read once per thread.

After this change the sweep reads one cheap fingerprint per sweep for up to ten watched PRs and does a full read only when something changed. Ported from GOAT 1 / v1 `PullRequestWatchReactor` (`planRead`, `readGroup`, `pass`); it builds on lane GH's GH-31 WIP, whose commit is kept.

- **Helper op `pr.watch_fingerprints`** (`apps/forge-helper/src/drivers/github-watch-batch.ts`): one aliased GraphQL request for 1–10 PRs on the pinned credential, returning `{status, remarks}` SHA-256 digests per PR with the v1 `PullRequestWatchFingerprint` fields. `status` covers state, mergeable, merge state, draft, head, check-run and status-context counts by state, and merge-queue removals on github.com. `remarks` covers comment, review and review-thread counts plus newest edits. A malformed alias answers `null`. The request is a background read: below the quota reserve, or on a GitHub rate limit, it answers `rate_limited` with the retry time.
- **Host forge** (`ForgeHost::pull_request_watch_fingerprints`): batches per host and credential, re-checks the credential before and after dispatch, and scopes both digests to it. It answers `NotOffered` for other forges and `Missing` for a GitHub PR without an answer, and fails the whole call only on a rate limit.
- **Host core** (`crates/goat2-host-core/src/core/pr_watch/reads.rs`, replacing `poll_one` and `sweep`):
  - Watches are grouped per PR, so all threads watching a PR share one read, and one fingerprint batch is requested per sweep.
  - A first read or a new watcher reads detail and activity.
  - With a fingerprint, detail is read only when `status` changed, a checks deadline is due, or the last check data was incomplete. Activity is read only when `remarks` changed or 30 minutes passed (this catches edits inside review threads).
  - A GitHub PR without an answer is reread every 10 minutes while quiet and every sweep while checks run. Forges without fingerprints keep today's full read every sweep.
  - At most 4 PRs are read at once. A rate limit stops the sweep and pauses later sweeps until `retryAt`.
  - One approvals read serves every watch of the PR.
  - Last-read state is kept in memory, so a quiet sweep writes nothing; the first sweep after a restart reads each PR once.
- **Unchanged:** `apply`, batched delivery (#4344), exactly-once wake ids, the 10 comment-only rule, approvals semantics, backoff and the 8-failure stop, and the 10% quota reserve.

Deviation from v1, as the brief asks: v1 also rereads a GitHub PR on every sweep while its checks run. Here the check counts by state in `status` carry that, and only missing or placeholder check data forces a reread.

### Requests per hour for 10 watched PRs (30 sweeps an hour)

| host forge reads | before | after, quiet PRs |
|---|---|---|
| fingerprint requests (1 GraphQL request for up to 10 PRs) | 0 | 30 |
| detail reads | 300 | 20 (the 30-minute reread) |
| activity reads | 300 | 20 |
| capabilities reads | up to 300 | at most 20, only alongside a detail read |
| **total** | **600–900** | **≈70–90** |

Each detail or activity read is itself several GitHub API calls in the helper, so the saving in GitHub requests is larger than this table shows. With three threads watching each PR, "before" triples (1,800–2,700) while "after" stays the same. A change costs one detail read when `status` changes, or one detail plus one activity read when `remarks` changes, shared by every watcher.

## Verification

Red first: `watchers_of_one_unchanged_pr_cost_one_fingerprint_request_per_sweep` (3 threads, 1 PR, 10 sweeps) against the base sweep failed with `Counts { fingerprints: [], detail: 30, activity: 30, capabilities: 30 }`, which is 3 reads per watch per sweep. After the change it makes 10 fingerprint requests, 1 detail read and 1 activity read.

New host tests use a counting fake GitHub forge and the sweep's test clock (`sweep_at`), with no sleeps. They cover: 1 fingerprint request per sweep and no reads after the first; a status change reads detail exactly once; a remarks change reads activity; 30 minutes force activity; the no-fingerprint fallback (running PRs every sweep, quiet PRs every 10 minutes); a rate-limited fingerprint stops all reads until the reset; and a rate-limited read stops the sweep with at most 4 PRs read at once.

Run on the rebased head (base `e4045062b2`):

- `scripts/disk-preflight.sh`: ok
- `cargo fmt --check`: ok
- `cargo test -p goat2-host-forge --lib watch_batch`: 3 passed
- `cargo test -p goat2-host-core --lib pr_watch`: 40 passed (includes the `extra_dispatch_pr_watch_hold` tests and the 6 new read-count tests)
- `cargo clippy -p goat2-host-forge -p goat2-host-core --all-targets -- -D warnings`: ok
- `cargo test -p goat2-host --test pr_card_state`: 5 passed
- `pnpm --dir apps/forge-helper test`: 191 + 262 tests, 0 failed (1 macOS-only skip) (includes the new `pr.watch_fingerprints` tests: aliasing, per-alias fallback, the status/remarks split, enterprise hosts without merge queue, the bounds, and `rate_limited` with retry time)
- `pnpm -r typecheck`: ok
- `pnpm check:ratchets`: ok
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings

Local review: Codex gpt-6.1-terra at xhigh, one round, no P0/P1. P2 fixed here: a failed shared read counts only against watches that were due, so a new watcher cannot push an older watch in backoff to the 8-failure stop. P2 left to fix forward: when the capabilities read gives no value, its retry waits for the next detail read (a change, or the 30-minute reread) instead of every 2 minutes.

NOT RUN: `cargo test --workspace`, the full CI lanes, and a live run against github.com. The fingerprint query is checked against fixtures and the vendored v1 query shape only.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (`apps/forge-helper/PROTOCOL.md`, `docs/PROVENANCE.md`, devlog `docs/design/devlog/2026-12-08-pr-watch-quota.md`).
- [x] Security-sensitive changes were explicitly reviewed (credential-scoped digests, pinned credential, quota reserve kept) and preserve the `full-access` default.
- [x] Contributor attribution: lane GH's GH-31 commit is kept with its authorship.
