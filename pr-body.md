## Summary

The owner's Mac showed GOAT's forge in a rate-limit pause almost continuously from 22:50 UTC (156–879 "forge rate limit reached" lines per 10 minutes). Meanwhile the same GitHub account had GraphQL 4,948/5,000 and core 2,849/5,000 left, and `pull_request.read` failed in 0.26 s without sending a request. A GitHub App user token, a Settings token and the gh token of one person share one 5,000-per-hour budget, so the pause was local state, not a drained pool. This PR ends such pauses when GitHub has quota again, cuts the second-largest spender (linked PR refreshes), and shows the forge quota in host diagnostics.

**Why the pause outlived the quota**

- The host keeps the helper's pauses so it can restore them after a helper restart, but it sent them with *every* request. On each request the helper's restore overwrote both `core` and `graphql` with `remaining: 0` until the stored deadline. A reserve on `core` therefore blocked GraphQL too, and `remaining: 0` refused even interactive reads (their floor is 1): those were the 0.26 s failures.
- The host copy only ever extended deadlines, and the helper reported only active pauses, so a lifted pause never left the host.
- A restored reserve sends nothing, so no real quota header could replace it.

**Fix**

- Host (`crates/goat2-host-forge/src/forge/helper.rs`):
  - Stored pauses ride with every request for a credential only until the helper process answers one of them with its own pause report. After that the helper keeps its own state.
  - The helper's report replaces the host's copy for that credential, and an empty report lifts it.
  - A cancelled call's late answer drops its pause and quota fields instead of failing the frame.
- Helper:
  - Every credentialed answer carries `pauses` (possibly empty) and, for GitHub, a value-free `quota` report.
  - `GitHubQuota` (an adapted v1 file, manifest updated) marks a restored reserve; any real observation replaces it, and a restore never replaces a balance seen on GitHub.
  - A background read refused while a restored reserve stands first asks GitHub's free `GET /rate_limit`, at most once a minute per credential, and reads once more if GitHub shows quota.
  - A limit GitHub itself reported still stands until its reset, and the 10% background reserve is unchanged.

**Which credential the host uses**

The host first uses a credential saved in Settings > Source control for that origin: a token, or GOAT's GitHub App sign-in. Failing that, Azure DevOps or Gitea logins for those hosts. Otherwise `GH_TOKEN` / `GITHUB_TOKEN`, else the gh CLI login. Host diagnostics now show which one is in use.

**Linked PR refreshes** (`crates/goat2-host-forge/src/forge/linked_refresh.rs`, `thread_pull_request`, `crates/goat2-host-core/src/core/pr_sync.rs`)

- Before, `thread_pull_request` read full detail for every linked PR, merged ones included. `pr_sync` re-read open linked PRs every minute, and every linked PR, merged ones included, at each turn end.
- Now merged PRs are never read again. Closed ones are read only on an explicit refresh, which catches a reopen. Open ones go through the batched fingerprint from #4427, which gains an `updated` digest of `updatedAt`, and are read only when it changed for that thread. Only the primary PR's detail is read.
- A rate limit keeps cached summaries, with no warning per PR.

**Diagnostics**

`HostDiagnosticsSnapshot.forgeQuota` lists, per credential:

- provider, origin and account;
- `source`: `settings`, `github-app` or `cli`;
- each bucket's limit, remaining and reset (and whether it was restored);
- active pauses with their end times.

No secret and no token fingerprint is included.

### Cost (worked out from the code paths, not measured live)

| | before | after |
|---|---|---|
| `thread_pull_request`, thread with 53 linked PRs (e.g. 40 merged/closed, 13 open) | 53 detail reads (each several GitHub calls) | 1 primary detail read + 2 fingerprint requests (≤10 PRs each) + summary reads only for changed PRs |
| `pr_sync` per thread with 13 open linked PRs, per hour | up to 13 × 60 summary reads + every linked PR (merged too) at each turn end | 2 fingerprint requests per sweep + summary reads only on change; merged PRs never |
| Reads while a stale restored reserve stands | all refused until the old deadline (up to an hour) | one free `/rate_limit` request, then normal reads if GitHub has quota |

## Verification

Red first: each of these failed on `141a31f5e8` (base before the rebase) before the change:

- host `a_pause_the_helper_no_longer_reports_is_cleared` (left `Some(..)`, right `None`);
- `a_stored_pause_goes_only_into_the_first_request_of_a_helper_generation` (the second request still carried `primary-quota-reserve`);
- helper `a restored reserve gives way to the real balance GitHub reports` (admit stayed `Failure`);
- `every credentialed answer reports the helper's current pauses and quota` (no `pauses` key);
- `a restored reserve is checked against GitHub's free rate_limit answer before refusing` (refused with no request);
- `merged_linked_prs_are_not_read_and_other_open_ones_only_when_their_fingerprint_changes` (merged and closed PRs read `(1, 1)`).

Run on the final head (rebased onto `4ff50f2b10`):

- `cargo fmt --check`: ok
- `cargo clippy -p goat2-host-forge -p goat2-host-core -p goat2-host-diagnostics --all-targets -- -D warnings`: ok
- `cargo test -p goat2-host-forge --lib`: 429 passed
- `cargo test -p goat2-host-core --lib -- pr_ forge diagnostics thread_pull`: 67 passed (includes `pr_watch` and the hold tests)
- `cargo test -p goat2-host-diagnostics --lib`: 50 passed
- `cargo test -p goat2-host --test pr_card_state`: 5 passed
- `pnpm --dir apps/forge-helper test`: 211 + 279 tests, 0 failed (1 macOS-only skip)
- `pnpm -r typecheck`: ok
- `pnpm check:ratchets`: ok
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings

Review: Codex gpt-6.1-terra at xhigh. Round 1 found two P1s, both fixed with regression tests:

- The linked fingerprint cache is now keyed per thread, so one thread reading a merge cannot hide it from another thread's card and settlement.
- Stored pauses now ride with every request until the helper reports, so a refused, cancelled or concurrent first request cannot lose them.

Round 1 also found three P2s, all fixed: an explicit refresh asks about closed PRs, an explicit refresh reads the detail of a terminal primary, and a first fingerprint is paired with an uncached read. Round 2 found one P1, fixed: the per-thread fingerprint was recorded before the caller saved the summary it read, so a cancelled refresh or a failed save could keep a stale copy. Each entry now stores the summary read with its fingerprint and hands it back when a thread copy differs. Round 2 P2, fixed: an explicit refresh reads every open and closed linked PR past the caches. Left by design: a merged or closed primary gets no detail read on an ordinary refresh.

NOT RUN: `cargo test --workspace`, the full CI lanes, and a live run against github.com. The probe and the fingerprint are checked against fixtures. `node apps/forge-helper/scripts/check-v1.ts` reports three drifts that are already present on `goat2` (`GitHubPullRequestApi.ts`, `gitHubPullRequestSearch.ts`, tsconfig paths); `GitHubQuota.ts` passes.

## Checklist

- [x] Scope stays focused and avoids unrelated cleanup.
- [x] Focused regression tests were added or updated for behavior changes.
- [x] Docs or provenance notes were updated when needed (`apps/forge-helper/PROTOCOL.md`, `apps/forge-helper/v1/manifest.json`, devlog `docs/design/devlog/2026-12-08-forge-quota-pause.md`).
- [x] Security-sensitive changes were explicitly reviewed: the probe uses the pinned credential only; diagnostics and wire carry no secret or token fingerprint; the background reserve is kept; the `full-access` default is preserved.
- [x] Contributor attribution: not applicable.
