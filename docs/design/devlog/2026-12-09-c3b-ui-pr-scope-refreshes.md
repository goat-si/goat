# C-3b UI: the Changes tab's Pull request scope and a pull request refresh consumer

## Goal
Follow-up to #4617 (`7f2dbf2085`), which landed the host's `DiffScope::Pr` (`crates/goat2-host-checkpoint/src/checkpoint/pr_scope.rs`)
and the web client's `watchPullRequestRefreshes` (`apps/web/src/host/pullRequestRefreshes.ts`) without UI wiring
(devlog `2026-12-08-c3b-pr-diff-scope.md` open gaps 1 and 2).

1. The Changes tab's scope menu offers **Pull request** (`vcs_diff` scope `pr`). It is disabled with a reason when the
   thread's card lists no linked pull request; a host-side unavailable answer (no linked PR, branch missing from the clone)
   shows its message with ways out, as the branch scope does.
2. `apps/web/src/v1/seam/state/pullRequests.ts` consumes `HostClient.watchPullRequestRefreshes`: when the feed's
   `revision` moves, open pull request reads (detail atom, shared summary watch) read again, and the Changes tab's `pr`
   list reads again. No polling or timers.

## Baseline
- Base `origin/goat2` `7fc45fb11c` (2026-12-09).
- `node scripts/audit-unwired-seams.ts` on the base: `ts:host_frame:pull_request_refreshes` already reads wired
  (`pullRequestRefreshes.ts` names the tag); the baseline was never lowered.

## Plan (files)
- `apps/web/src/v1/seam/packages/client-runtime/src/state/review.ts`: `pr: { sourceKind: "branch-range", title: "Pull request" }`.
- `apps/web/src/v1/diffPanelStore.ts`: selection kind `"pr"` beside uncommitted/staged/unstaged (persisted as is; no migration:
  older stores never hold it).
- `apps/web/src/v1/seam/state/review.ts` `source()`: the `pr` list is a `branch-range` source naming its base/head refs.
- `apps/web/src/v1/components/DiffPanel.tsx`: new prop `linkedPullRequestNumbers`; menu item `pr` (disabled + "No linked
  pull request" when empty); trigger label "Pull request #N" for exactly one link else "Pull request"; `selectScopeValue`
  accepts `pr`; the branch-unavailable block also covers `pr` ("Pull request comparison unavailable" + host message).
- `apps/web/src/v1/seam/goat2/changes/V1ChangesSurface.tsx`: passes the card's `pullRequests` numbers; with scope `pr`
  the workspace mutation token also carries the pull request refresh revision so the list reads again.
- `apps/web/src/v1/seam/state/pullRequests.ts`: `watchPullRequestRefreshRevision(client, onMove)` (calls `onMove` each time
  `revision` moves after the first value seen) and `usePullRequestRefreshRevision(client)`; the detail atom re-runs
  `pullRequestGet` and `retainPortWatch` re-runs `port.getPullRequest` on a move.
- `scripts/unwired-seams-baseline.json`: lowered with `--update-baseline` (counts only fall).

## Tests (red first)
- `pullRequests.test.tsx` (jsdom, real `HostClient` over a fake transport): host_status `threadPrTracking: true` subscribes
  the feed; a `pull_request_refreshes` epoch change sends a second `pull_request_get` and the detail atom shows the new
  state; the first epoch and a repeated epoch send none. Same for `useSharedPullRequestSummary` through the ForgePort.
- `V1ChangesSurface.browser.test.tsx` (Chromium): a card with one linked PR offers "Pull request"; a pick sends
  `vcs_diff` scope `pr`, reads each file's patch over the listed range, labels the trigger "Pull request #N"; a card with
  none shows the item disabled; a host unavailable answer shows its message; a refresh epoch move reads the `pr` list again.

## Audit (A gate, Grok `xai/grok-4.7`)
- P1 (taken): a read after a moved epoch must pass `refresh: true`. Without it the ForgePort answers from its 60 s cache
  (`forgePort.ts` `getPullRequest`) and the host serves its cached surface; v1 `prMethods.ts` marks a read owed after a moved
  epoch and sends `refresh` on it. The port watch also skips re-reads while the port is disabled. Tests assert
  `refresh: true` on the wire after a warm port cache and no read after `forge: false`.
- Lifetimes: the detail atom's refresh watch starts in `load()` (forge capability true only) and stops with the live
  subscription (`stopLivePr`: capability off, re-load, finalizer); each re-read bumps `generation`. The port watch stops in
  `entry.stop` and drops answers older than its latest read.
- Fix-forward taken: the pr header names the range the host read (head -> base), so several linked PRs stay legible.

## Check (C gate, same Grok reviewer, `7c745f5fb3`)
- C-GATE: PASS (A-gate P1 confirmed closed; no new P0/P1).
- Fix-forward taken before the PR: a failed refresh `pull_request_get` replaced a shown detail with a failure; it now keeps
  the shown detail (a first read's failure still shows). Red: the extended detail test failed with
  `expected false to be 'merged'`; green after.
- Fix-forward left: `watchForgeCapability` calls `load()` on every `forge: true` host_status, not only on the rising edge
  (pre-existing); the recreated refresh watch takes the current revision as its baseline, so no move is lost, but each
  such frame re-reads and resubscribes.

## Decisions
- The Pull request item stays visible and disabled ("No linked pull request") when the card lists none, rather than
  hidden, so the scope is discoverable; a stored `pr` selection whose link went away shows the host's unavailable sentence
  with the uncommitted / this-turn ways out (the base crashed here: `GIT_REVIEW_SCOPES.pr` was undefined).
- `watchPullRequestRefreshRevision` stays module-private; `usePullRequestRefreshRevision` is the export the Changes tab uses.
- Baseline: only `ts:host_frame:pull_request_refreshes` is removed from `scripts/unwired-seams-baseline.json` (it already
  read wired on the base); other lanes' improvements are left for their own updates.

## Verification Proofs
- Red first, browser (`vitest run --project browser src/v1/seam/goat2/changes/V1ChangesSurface.browser.test.tsx`) on the
  base code: 3 new tests failed, 8 passed; the stored-`pr` case threw `Cannot read properties of undefined (reading 'title')`.
  After: 11 passed.
- Red first, unit (`vitest run --project unit src/v1/seam/state/pullRequests.test.tsx`) with the base `pullRequests.ts`:
  2 failed (no `subscribe_pull_request_refreshes`), 6 passed. With the fix but `refresh: true` removed: the same 2 failed
  (frame without `refresh`; the port cache answered and sent no second `pull_request_get`). After: 8 passed.
- `vitest run --project unit src/v1/seam/state src/v1/seam/goat2/changes src/v1/components/DiffPanel src/v1/diffPanelStore src/host/pullRequestRefreshes.test.ts`:
  26 files, 142 passed.
- `vitest run --project browser src/v1/seam/goat2/changes src/v1/seam/goat2/forge`: 28 files, 309 passed.
- `pnpm --filter @goat2/web typecheck`: exit 0. `pnpm check:ratchets`: exit 0. `node scripts/check-discipline.ts`: 0 findings.
- Screenshots (headless Chromium, fake host scene): before (base) scope menu without Pull request; after: menu with
  "Pull request #4630", the pr scope list with its head -> base header, and the disabled item for a thread without a link.

## Open Gaps
1. The pr scope still reads local refs only (no fetch); GOAT 1's forge-backed PR diff (`PullRequestCodeTab.tsx`) is not lifted.
2. Other pull request caches in `forgePort.ts` (timeline, PR diff, lists) do not follow the refresh epoch yet.

## NOT RUN
- NOT RUN: full `pnpm --filter @goat2/web test` / whole browser project (targeted suites above only).
- NOT RUN: packaged-app check against a live host with a real linked PR.

