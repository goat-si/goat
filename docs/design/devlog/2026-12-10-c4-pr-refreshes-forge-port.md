# C-4: Pull Requests list, PR detail checks and the Pulls screen follow host refresh epochs

## Goal
Track C-4 (Part 3/5): `HostFrame::PullRequestRefreshes` refreshes the Web Pull Requests surfaces on a host push, with no
polling; `DiffScope::Pr` wired end-to-end; obsolete pull request `PLANNED` text and gates removed.

## Baseline
- Base `origin/goat2` `96ca4710a1` (2026-12-10).
- Already landed (C-3b, #4617 `7f2dbf2085`, #4627 `670d39d8d4`; devlog `2026-12-09-c3b-ui-pr-scope-refreshes.md`):
  `DiffScope::Pr` (`crates/goat2-host-checkpoint/src/checkpoint/pr_scope.rs`, linked PRs set in
  `crates/goat2-host-core/src/core/host_open.rs`), the Changes tab's Pull request scope, and the refresh feed consumers in
  `apps/web/src/v1/seam/state/pullRequests.ts` (detail atom, shared summary watch, Changes `pr` list).
- `apps/web/src/planned/registry.ts` and `V1ThreadRightPanel` hold no pull request `PLANNED` entry; the Pull Requests
  launcher gate left is the host forge capability, which is real.

## Gap
The right-panel Pull Requests list (`V1PullRequestsSurface`), the PR detail surface with its checks
(`V1PullRequestDetailSurface`) and the Pulls screen (`V1PullRequestsScreen`) read through the ForgePort
(`apps/web/src/v1/seam/goat2/forge/forgePort.ts`), which ignored the refresh feed: they refreshed only by hand, by a
`pull_request_changed` push for an open detail, or when a 15-60 s port TTL ran out on the next read.

## Change
- `forge/pullRequestRefreshRevision.ts` (new): `watchPullRequestRefreshRevision` (moved from `state/pullRequests.ts`) and
  `OwedRefreshes`, v1 `packages/v1/client-runtime/src/goat2/prMethods.ts` `takeRefresh` / `restoreRefresh` /
  `oweRefreshForEveryRead`.
- `createHostForgePort` watches the revision while subscribed. A move drops the thread, PR, timeline and label caches, owes
  each reference one `pull_request_get` with `refresh: true` (given back when that read fails), and moves `version` and
  `listVersion`, so every view keyed on them reads again. Reads started before a move never fill a cache.
- `thread_pull_request` and `pull_request_list` are read again without `refresh`, as in v1 (only summary/detail reads were
  forced); the host bumps the epoch after it persisted or invalidated the data.

## Tests (red first)
- `forge/forgePort.refreshes.test.ts`: 5 of 6 failed on the base port (no `subscribe_pull_request_refreshes`); all pass.
- `forge/pullRequestRefreshLive.test.tsx` (jsdom, real `HostClient`): the open Pull Requests tab sends a second
  `thread_pull_request` on a moved epoch and shows the new answer; failed with the base `forgePort.ts`, passes now.

## Audit (A gate, Grok `xai/grok-4.7` xhigh, on `df27a2fc5a`): FAIL, two P1 taken
- P1: `pull_request_list` coalesced on a key without the epoch, so the Pulls screen's re-list after a move joined a list
  flight started before it. The flight key now carries the epoch. Red: the new list test sent 1 frame, not 2.
- P1: a `pull_request_get` started before a move still wrote its summary into the cleared thread cache
  (`updateCachedThreadsForSummary`). It now writes nothing when the epoch moved. Red: the thread read answered "Old".
- Fix-forward taken: a move also clears the diff and file-contents caches; a failed refreshing read gives its owed
  refresh back only if no later move owed every key again.
- Fix-forward left (P2): with a PR's status indicator and its detail atom both live, one move sends two forced
  `pull_request_get` reads for it (both from C-3b `state/pullRequests.ts`; v1 `prMethods.ts` `refreshingReads` runs one
  per reference). v1 also forces a checks read when the last fresh detail is over 15 s old (`CHECKS_FRESH_MS`); GOAT 2
  keeps the `subscribe_pull_request` check polling for an open detail instead.

## Check (C gate, same Grok reviewer, `21f1d135ba`): PASS
- Both A-gate P1s confirmed closed; no new P0/P1.
- Fix-forward taken before the PR: the GitHub-wide search flight key and the label read carry the epoch, so neither joins
  a pre-move flight nor refills the cleared label cache.
- Fix-forward left: the two P2s above.

## Verification Proofs
- `vitest run --project unit src/v1/seam/goat2/forge src/v1/seam/state src/v1/seam/goat2/changes src/host/pullRequestRefreshes.test.ts`:
  58 files, 415 passed.
- `pnpm --filter @goat2/web typecheck`: exit 0. `pnpm check:ratchets`: exit 0 (`file-lines-over-1000` 0/0,
  `host-core-src-lines` unchanged: no Rust change). `pnpm check:i18n`: 0 problems. `python3 scripts/v1-lift.py --check`:
  0 problems. `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- Playwright (fake host, 1440x900) Light and Dark screenshots of the Pulls screen with the PR detail, uploaded to the PR.
