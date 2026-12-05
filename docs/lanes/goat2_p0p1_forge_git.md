# Forge and Git P0/P1 lane

Source audit at GOAT 2 `91612e634` and GOAT 1 `origin/dev@98ff572b9`. The relay carries GOAT 2. The GOAT 1 ref was fetched from the upstream repository named in README.

| Slice | Finding | Work and verification |
|---|---|---|
| S1 | Open. Each call at `forge/host.rs:1637` starts the raw status pipeline. Caller-specific publish and PR enrichment follow it. | Coalesce per worktree. Exercise concurrent readers and count actual Git launches before and after. Cover alias paths, different options, freshness and cancellation. GOAT 1 reads local status at `apps/server/src/vcs/GitVcsDriverCore.ts:1755` and reuses an upstream read in `VcsStatusBroadcaster.ts:578`. |
| S2 | Pull landed in `e0619b09d` and `3394f420d`. Mobile registers vcsPull in `packages/v1/client-runtime/src/goat2/gitMethods.ts:974`. The host routes it in `goat2-host-core/src/core/commands.rs:7975`. | Verify fast-forward, divergence refusal and client receipt. GOAT 1 implements pull at `GitVcsDriverCore.ts:2348`. |
| S3 | Push landed in `18e9bb48c`. Coverage includes unpublished branch counts and preservation of a tracked shared base at `git_actions/upstream_tests.rs:36` and `git_actions/push_tests.rs:126`. | Run regressions and inspect destination and caller behavior. GOAT 1 resolves push destination at `GitVcsDriverCore.ts:2101`. |
| S4 | PR reads landed in `9f333005c` and `9d37699aa`. The helper validates selected commits against timeline membership at `apps/forge-helper/src/drivers/pr-reads.ts:48`. Local authored SHAs are computed at `checkpoint/authored.rs:247` and absent from `DiffScope`. | Verify PR reads, then implement local thread and turn commit listing and issued single-commit patch reads. GOAT 1 exposes PR commits at `packages/contracts/src/pullRequest.ts:708` and filters authored SHAs for checkpoint paths at `apps/server/src/vcs/checkpointAuthoredPaths.ts:180`. |

The landing desk owns integration. Each changed slice requires red/green proof, independent host/contract review and verification after merging the current integration tip. This lane records the desk's squash SHA before cleanup.

Baseline verification at `91612e634` ran `cargo test --locked -p goat2-host-forge --lib git_actions::`. All 102 selected tests passed, including pull, push and upstream count tests.

The client adapter baseline passed all 14 tests in `gitMethods.test.ts` and `gitPullCapability.test.ts` via `pnpm --filter @goat/client-runtime test src/goat2/gitMethods.test.ts src/goat2/gitPullCapability.test.ts`. The PR baseline passed all 5 tests in `src/goat2/prMethods.reads.test.ts` using the same runner. Both helper suites passed (4 each), using the package test command's Node imports for `test/pr-reads.test.ts` and `test/v1/pr-reads.test.ts`.

## S1 verification

Eight simultaneous passive readers in one worktree launched **64 Git children, 8 porcelain** on the original code and **15 Git children, 1 porcelain** with S1. Both counts include the eight worktree discovery calls. At `bf36904f5`, the four concurrency tests passed 50 times on cc-07 under four CPU load processes with `RUST_TEST_THREADS=4`, one test binary at a time. Every run measured 15/1. The harness reaped the load processes. The full forge crate passed 282 unit tests, and forge Clippy passed with warnings denied. Web seam checks passed 4 tests, client-runtime Pen seams passed 2, and repository ratchets passed.

Independent Terra review at `bf36904f5` found no P0/P1 blockers. The global two-read limit covers the raw scan. Discovery and optional branch totals can issue additional Git commands. The short TTL limits reuse, and idle snapshot storage is reclaimed on later worktree access. The reviewer identified both as P2 follow-ups. GOAT 1 queues refresh requests at `apps/server/src/vcs/VcsStatusBroadcaster.ts:520`.

S2 and S3 were verified as existing behavior. Local thread/turn commit listing in S4 remains open.

S2 has no new product diff. S1 READY. Verify existing mobile-to-host fast-forward pull at 3394f420d, including refusal to merge a divergent history. GOAT 2 baseline updated to `adab277a3`.

S3 has no new product diff. S2 fast-forward tests passed. Verify safe publication and upstream counts against landed squash 18e9bb48c. GOAT 2 baseline updated to `adab277a3`.

## S4 verification

The PR side already serves timeline commits and scoped diff reads. On cc-12 the existing host WS tests for both PR reads and fast-forward pull passed, as did all five Rust seam checks on `bf36904f5`.

The local host now serves `vcs_commits` for a thread or run and accepts `vcs_diff` with `scope: "commit"` and a full `commitSha`. Sealed turns store bounded metadata in the rebuildable checkpoint index. Current workspace refs identify the cached turn. Thread reads compare the branch with its review base. A selected commit issues the first-parent range (empty tree for a root) and listed paths for patch and file-content reads. Local, phone and peer handlers use the existing read permissions and concurrency limits. The web host client and client-runtime wire transport expose the reads. A visible picker needs changes across the lifted Changes panel, its selection state and preview cache; this slice delivers the host portion.

The contract regression first failed on the unknown `vcs_commits` frame and lost `commitSha`. Generated artifacts, roundtrips and new contract tests passed (52 total). The real host WS test on `64a273d20` listed the same real commit at thread and turn scope, read its patch and rejected a base commit outside the turn. A separate red/green test covered reusing a thread index after changing workspace. Full pnpm workspace typecheck, repository ratchets, v1 lift check, web host/remote tests (21) and client-runtime wire tests (23) passed during verification.

Independent R1 identified an omitted commit when a run switched to an unrelated branch. The regression failed with only the post-checkout commit. The fix reads creations between the two checkpoints' recorded HEAD reflog positions, including their intra-second ordinals. With both commits present the single-commit diff is selectable. Checkpoints without retained matching marks fall back to captured-head ancestry and the existing import filter. All 86 checkpoint unit tests passed after the fix.
