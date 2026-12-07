# Forge pull request watch transitions

## Goal
Wake once when a watched pull request newly requires rebasing, and include same-read news in terminal wakes.

## Baseline & audit evidence
Observed baseline `44ce252344d08c0d7726396999a0b4f505bfd3a7`; GOAT 1 `98ff572b9c2c2a4b1d2f8aeb7a7536cae7132c84` `apps/server/src/orchestration-v2/pullRequestWatch.ts:134-145,305-330,525-528` baselines, resets on head changes, and suppresses idle notifications; `packages/contracts/src/settings.ts:941-946` sets a three-day default.

## Verification proofs
Observed: `cargo test -p goat2-host-core rebase_transition_is_baselined_deduplicated_and_rearmed --lib` failed on baseline at the expected missing rebase wake (1 failed).
Observed: the same command passed on GH-02 (1 passed, 0 failed).
Observed: `cargo fmt --check` passed; `cargo test -p goat2-host-core pr_watch --lib` passed (11 passed, 0 failed) on the stacked changes.
Observed: `cargo test -p goat2-host --test pr_card_state pr_watch` passed (2 passed, 0 failed); covers progress wakes and the three terminal scenarios. `cargo clippy -p goat2-host-core -p goat2-host-mcp-catalog --all-targets -- -D warnings` passed. Build produced zero `.dSYM` bundles. These checks ran on code at `be9a1d43b8`.
NOT RUN: GH-03 failing-first proof; `pnpm -r typecheck` and `pnpm check:ratchets` (no Node dependencies installed); unrelated helper and browser suites (Rust-only slice).

## Decisions and open gaps
The existing Rust watcher has no configurable watch policy; use the GOAT 1 three-day default for conflict and rebase suppression. GOAT 1 `PullRequestWatchReactor.ts:728-737` stops on a terminal read before evaluating news; the requested terminal-news behavior is an intentional improvement.

GH-02 branch `goat2_forge_gh02_rebase_wake` tip `c5bfc39463`; GH-03 builds on that commit. Terminal reads fetch activity and deliver available news together with the terminal notification. If activity is unavailable, the existing terminal delivery still proceeds.
