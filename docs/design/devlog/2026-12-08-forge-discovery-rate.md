# Forge discovery rate reduction (RL-B)

WIP on `5c197f2398d5f10333b11679a883a8aaf55075be`. GOAT 1 `ThreadPullRequestService.ts:159,213-246,490-515` filters subagents, groups project/cwd/branch, and wakes on events; `noPullRequestRechecks.ts:1-56` limits empty-branch rechecks to four with a 30-minute to 24-hour idle-scaled interval; `PullRequestSyncReactor.ts:60-65,380-399` describes linked-PR cadence. T3 Code is pinned at `333cad380384dd42cf30c33c5cb95c57c404ca8b`.

The implementation in progress adds the grouped scheduler, worker exclusion, linked-read cadence and host mutation invalidation signal. A failing-first scheduler test and a worker-filter test were run; a 20-thread single-branch lookup test passed on an earlier tree. The current tree still needs verification of the push wake, out-of-process commit detection, and all requested gates.

NOT RUN: current-tree integration, push-wake and request-count tests; host-core/forge/host clippy and checks; pr_sync/pr_watch, forge_wiring and host-forge suites.

Follow-up WIP: the reactor now reads local HEAD and upstream identities once per empty branch group on each sweep, resetting the empty-result backoff when either changes. Host-mediated commits and pushes emit an immediate discovery invalidation. Matching-branch links are distinguished from unrelated linked PRs. Direct per-thread refresh remains available for worker threads. These changes have not yet been tested on the combined tree.
