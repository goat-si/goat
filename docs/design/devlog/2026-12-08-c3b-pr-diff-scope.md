# C-3b: the Changes tab's `pr` scope and the pull request refresh feed in the web client

## Goal
The Changes tab's `pr` scope (`DiffScope::Pr`) shows the files of the thread's linked pull request instead of
"The pr scope is not available yet.", and the web host client subscribes to the host's `pull_request_refreshes`
epochs (`HostFrame::PullRequestRefreshes`), which had no web subscriber.

## Baseline & Audit Evidence
- Baseline `d61e5c523a` (goat2, 2026-12-08).
- Observed: the brief's path `crates/goat2-host-core/src/checkpoint/mod.rs` is a re-export shim; the scope match is in
  `crates/goat2-host-checkpoint/src/checkpoint/mod.rs` (`diff_list_once`), where `DiffScope::Pr` fell into the
  `_ => Unavailable` arm.
- Observed: linked pull requests live in the forge's in-memory/persisted thread links
  (`ForgeHost::linked_thread_prs`, `crates/goat2-host-forge/src/forge/host/thread_links.rs`), projected on cards
  only at serve time, so the checkpoint service cannot read them from the thread store.
- Observed: `apps/web/src/host/` never sent `subscribe_pull_request_refreshes`; v1 client-runtime
  `packages/v1/client-runtime/src/goat2/prMethods.ts` (`hostRefreshes`) is the reference behavior.

## Decisions
- The checkpoint service takes a `LinkedPullRequests` lookup (`set_linked_pull_requests`, same pattern as
  `set_folder_claim`); `host_open.rs` wires it to `ForgeHost::linked_thread_prs` through a weak reference. Local,
  phone and peer `vcs_diff` paths all reach it through `diff_list_with`, so no router changed.
- `pr` scope = `merge-base(base, head)..head`, refs from this clone only (no fetch): base prefers
  `<primary remote>/<base>` then the local branch; head prefers the local branch (the thread's work) then the remote one.
  With several linked PRs: the one whose head is the checked-out branch, else the newest open, else the newest.
- Review r1 P1 (fixed): the list and its issued patch range are an exact commit range (`diff_range` exact,
  `issue_range(commit_range = true)`); the checkpoint turn-start rewrite of `from` dropped files when the PR head
  merged a branch whose own merge had the merge base as second parent. Red: the merge test listed only
  `feature.txt`; green after the fix. An oversized list errors (raw numstat overflow is an error) and reads
  unavailable, never a silent prefix.
- Review r1 P1 (not taken in this lane): the Changes tab's scope table
  (`apps/web/src/v1/seam/packages/client-runtime/src/state/review.ts`) has no `pr` entry, so the packaged UI cannot
  ask for the scope yet. That file is v1 seam UI outside this lane's files and needs the UI screenshot gate; it is the
  first open gap below.
- Unavailable reasons are sentences in `DiffList.message` (no linked PR; base or head branch missing from the clone,
  naming branch and PR number; no common commit; branch names git cannot read). A typed reason code would change
  `goat2-contracts`, which is outside this lane.
- Web: `PullRequestRefreshesFeedController` (`apps/web/src/host/pullRequestRefreshes.ts`) subscribes only while
  `host_status.threadPrTracking` is true, renews on reconnect, keeps the epoch across reconnects, and bumps
  `revision` once per changed epoch. `HostClient.watchPullRequestRefreshes` exposes it.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_c3b_diffscope_pr | C-3b lane | checkpoint pr scope, web refresh feed | see PR |

## Verification Proofs
- Red first: `cargo test -p goat2-host-checkpoint --lib -- pr_scope` with the old arm: 5/5 failed ("The pr scope is
  not available yet."); after the change `cargo test -p goat2-host-checkpoint --lib`: 102 passed (6 pr_scope tests, incl. the merge-topology regression).
- `cargo clippy -p goat2-host-checkpoint -p goat2-host-core --all-targets -- -D warnings`: clean.
- `cargo fmt --check`: clean.
- `vitest run src/host/pullRequestRefreshes.test.ts`: 6 passed.
- `pnpm --filter @goat2/web typecheck`: exit 0. `pnpm check:ratchets`: exit 0.

## Open Gaps
1. The Changes tab cannot select `pr`: add it to `GIT_REVIEW_SCOPES` (v1 seam state/review.ts) with an e2e test
   and a screenshot (separate UI lane).
2. No UI consumer reads `watchPullRequestRefreshes` yet: the v1 seam's pull request state
   (`apps/web/src/v1/seam/state/pullRequests.ts`) is outside this lane; next step is to re-read PR data there when
   `revision` moves.
3. The `pr` scope does not fetch; a PR whose branches are not in the clone reads unavailable until a fetch. GOAT 1
   could read the forge's own PR diff (`packages/v1/source-control-github/src/server/gitHubPullRequestDiff.ts`); a
   forge-backed fallback would also cover fork heads.
