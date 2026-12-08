# Forge discovery rate reduction (RL-B)

WIP on `5c197f2398d5f10333b11679a883a8aaf55075be`. GOAT 1 `ThreadPullRequestService.ts:159,213-246,490-515` filters subagents, groups project/cwd/branch, and wakes on events; `noPullRequestRechecks.ts:1-56` limits empty-branch rechecks to four with a 30-minute to 24-hour idle-scaled interval; `PullRequestSyncReactor.ts:60-65,380-399` describes linked-PR cadence. T3 Code is pinned at `333cad380384dd42cf30c33c5cb95c57c404ca8b`.

The implementation in progress adds the grouped scheduler, worker exclusion, linked-read cadence and host mutation invalidation signal. A failing-first scheduler test and a worker-filter test were run; a 20-thread single-branch lookup test passed on an earlier tree. The current tree still needs verification of the push wake, out-of-process commit detection, and all requested gates.

NOT RUN: current-tree integration, push-wake and request-count tests; host-core/forge/host clippy and checks; pr_sync/pr_watch, forge_wiring and host-forge suites.

Follow-up WIP: the reactor now reads local HEAD and upstream identities once per empty branch group on each sweep, resetting the empty-result backoff when either changes. Host-mediated commits and pushes emit an immediate discovery invalidation. Matching-branch links are distinguished from unrelated linked PRs. Direct per-thread refresh remains available for worker threads. These changes have not yet been tested on the combined tree.

The next implementation step invalidates the forge's negative cache when the locally observed HEAD or upstream identity changes, and treats a linked PR for a different branch separately from the current branch. The 20-thread request-count test was extended to cover an out-of-process commit and an explicit mutation invalidation. These latest changes still need the current-tree tests and gates; load has remained above the requested threshold.

Current-tree integration: `cargo test -p goat2-host --test pr_card_state sweep_twenty_threads_on_one_branch_uses_one_discovery_lookup` passed. It creates 20 threads on one branch, observes one forge lookup, commits outside GOAT and observes a new lookup, then sends the host invalidation and waits for the wake. The first version of the test failed because its cache reset raced the running reactor; the corrected test measures before startup and waits for the invalidation subscription before signalling. The scheduler ignores unusable cwd groups and does not confuse a different-branch linked PR with the current branch.

NOT RUN: final current-tree policy/watch suites, forge_wiring, host-forge suite, host/core/forge clippy and host/core checks.

The expanded 20-thread integration test passed with exactly one initial lookup, a second after an external commit, a third after an external push, and an immediate lookup after the host mutation signal. `pr_sync` unit tests passed (3), `pr_watch` unit tests passed (40), host `forge_wiring` passed (72), the full host-forge suite passed (436), host/core `cargo check --tests` passed, and host/core/forge clippy passed on the pre-rebase tree. The feature branch is being rebased onto the integration tip that split the forge host module; the expanded integration test and affected gates need to be rerun after conflict resolution.

NOT RUN: post-rebase verification.

After the forge-host split, the branch was rebased onto `f611966c95242bd9c735ff722a68915d5f6aa3f4`; discovery APIs moved to `host/discovery.rs`, mutation hooks to `host/git_ops.rs`, and the explicit refresh hook to `host/vcs_status.rs`. The expanded 20-thread request-count, external commit, external push and host invalidation test passed on this rebased tree. Formatting was applied.

NOT RUN: rebased-tree pr_sync/pr_watch, forge_wiring, host-forge, host/core/forge clippy and host/core checks.

Final validation on the slice rebased onto `d2316b805d2d5d85f1563255bd24033352ce924b`: `cargo fmt --check`, `cargo clippy -p goat2-host-core -p goat2-host-forge -p goat2-host --all-targets -- -D warnings`, and `cargo check -p goat2-host-core -p goat2-host --tests` passed. `cargo test -p goat2-host-core --lib pr_sync` passed 3 tests, and `--lib pr_watch` passed 40. The expanded 20-thread `pr_card_state` test passed, including external commit, push and host invalidation. The full host-forge suite passed 437 tests. The full `forge_wiring` run passed 72 and failed the known `vcs_live_status_capability_subdir_edits_cli_git_and_auto_fetch_interval` watcher with `ws frame before timeout: Elapsed(())`; that exact test passed in isolation (49.51s). The preceding rebased tree's complete forge_wiring run passed all 73 tests. The test and doc-only verification changes do not alter runtime code.

Review fixes in progress: automatic child events now retain run-completion discovery and linked-PR refresh; settled startup groups are queued and drained four at a time; periodic revision probes are limited to four rotating groups and run in a background sweep task. Added failing-first policy tests for child completion, eleven backfill groups and rotating probe limits. The six pr_sync policy tests pass on the pre-rebase tree. Full live-host regression, rebase and requested gates remain pending.
