# Linux host and sandbox test failures

## Goal and plan

Board lane 6 on `goat/658bc293`, based on `a1c3aceb5fcea51ad6dbbdc40a97735c1f98d8a4`.
Reproduce the eleven failures in jobs 154112308248 and 154112308403 of run 49996487111.
Check managed Chromium launch, popup guards and limits, upload requests, cleanup preview and
confirmation, pinned fork pushes and the POSIX exec guard. Preserve the one-hour grace period,
the fork destination and conflicting ref checks, and rejection of unsafe search paths. No wire,
schema or persistent state changes. Verify both browser variants and Git versions, repeat on
four cores, run all five packages and static checks, then request an independent head review.

## Audit at the base

- Observed all five direct CDP failures with full Chrome 160. The same tests passed with
  chrome-headless-shell. The launch arguments in `crates/goat2-host-screen/src/direct_cdp/process.rs:118`
  leave the popup blocker enabled. Chrome also requests a favicon from the upload server.
- Observed the early preview failures on four cores. The checkout in
  `crates/goat2-host-worktree-runtime/src/worktree/host_tests.rs:3045` can still install a
  refreshed index after the fixture backdates it. See `crates/goat2-host-worktree/src/worktree/index_refresh.rs:94`
  and the newest timestamp in `crates/goat2-host-worktree/src/worktree/cleanup_fs.rs:34`.
- Both fork tests failed with Git 2.56.1. In a local bare repo a URL push updated origin/main
  itself, then the compare-and-swap at `crates/goat2-host-forge/src/forge/git_actions/push.rs:726`
  failed because the expected previous commit was stale.
- The projects test rejected the runner's world-writable pipx directory. Reproduced with a
  world-writable PATH entry. The literal in `crates/goat2-sandbox/src/exec_guard.rs:193` does
  not read ambient PATH. Its assertion depends on directory permissions. The other core tests
  accepted the system bin pair, implicating the additional local bin directory by inference.

## Decisions and branch

Fast-forwarded to `9e72e4ffa17b7976f46da01c2f999d4b1a2773fc` before the code commit
`491e91c8300634a07e9535ea3dd6c88ca7a765b1`. This fix is outside the release cut itself.

- Allow scripted popups in managed Chromium. The browser still pauses new targets before
  adoption, applies interception and checks tab limits. Supply an inline icon in the upload
  fixture so its existing no-extra-requests assertion remains strict.
- Reuse the preview starvation test's direct Git fixture for aged worktrees. The trace showed
  a deferred index rename between backdating and the preview write. Longer waits would
  still leave a race, and changing the cleanup age rule could remove a recent checkout.
- Keep the pinned push and expected-old-value update. On failure verify the full ref and
  exact pushed object ID without writing it again. Simulate both a matching and a conflicting
  update after Git returns, and assert the conflicting commit survives and no PR is created.
- Run the capture test in children with explicit safe and unsafe paths. Use the system bin
  pair in the exec guard positive case. No production PATH filtering or sandbox defaults changed.

## Verification on 491e91c830

- Four-core affinity with two busy workers on the same cores and four Rust test threads.
  Ran 12 rounds of the 5 browser cases, 6 cleanup cases, 4 fork cases, 1 capture test
  with an unsafe ambient path and 3 exec guard cases. All 228 passed, zero ignored.
  Used full Chrome 160 and a scratch copy of Git 2.56.1. The alternate focused checks
  with chrome-headless-shell and Git 2.43 passed 5 and 4 respectively.
- `cargo clippy -p goat2-host-screen -p goat2-host-worktree-runtime -p goat2-host-forge -p goat2-host-projects -p goat2-sandbox --all-targets -- -D warnings` exited 0.
- `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` checked
  67 crates with zero violations. `node scripts/check-discipline.ts 9e72e4ffa1 HEAD` reported
  zero findings. The discipline harness passed all 10 tests. `git diff --check` passed.
- `cargo fmt --check` and `pnpm check:ratchets` exited 0. No ceiling changes.
- `cargo test --locked --no-fail-fast -p goat2-host-screen -p goat2-host-worktree-runtime -p goat2-host-forge -p goat2-host-projects -p goat2-sandbox`
  passed twice with four-core affinity. Each run had 1,979 passes including one doctest,
  zero failures and five existing ignores, excluding the nested test process from the count.
  The full Chrome run with scratch Git 2.56.1 emitted maintenance option errors from mixed
  Git helpers. The system Git 2.43 and headless shell run had no such errors. Both browser
  runs used the test machine's renderer sandbox opt-out because Chromium could not launch
  with its sandbox here.

NOT RUN: hosted CI on this branch, platform-specific non-Linux checks and the pre-existing
ignored benchmarks, signed-in Aside check and standalone lock-holder child.
