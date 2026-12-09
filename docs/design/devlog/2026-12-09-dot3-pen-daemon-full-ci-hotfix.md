# Nightly .3 full-CI blocker: Pen daemon tests and Windows cross-lint

## Goal
`CI lane=full` run 48310389190 on `origin/goat2` 9036d9bec1 passes `Pen (Go)` and `Windows cross-lint` again,
without weakening the account, deletion and relay guards #4819 (79df80cceb) added.

## Baseline & Audit Evidence
- Observed on 9036d9bec1 (`go test -count=1 ./internal/daemon -run ...`): four deterministic failures,
  `TestAnAccountDeletionInterruptedBeforeItsDisconnectStillHoldsAfterARestart`, `TestDirectModeUpgradeForgetsRelayWinners`,
  `TestPostRegisterEntitlementReplacesPreRegisterTokenAndUnlocksRelay`, `TestZeroRelayAnonymousBootGateSignInLogoutAndDeleteLifecycle`.
- Observed: `TestTwoStepAccountLoginControlFlowReceivesEntitlementAndConnects` failed 8/20 runs of the base test binary
  with `entitlement.token mismatch`.
- Reported by the coordinator: Windows clippy `-D warnings` errors at `crates/goat2-host-speech/src/speech/helper.rs:49`
  (never-read `pid`) and `crates/goat2-host-device/src/physical_ios/native_daemon.rs:157` (unused `child`), from #4795.
- Observed: `node scripts/check-discipline.ts 462635379f 9036d9bec1` reported 1 finding,
  `crates/goat2-host-cua/src/cua/live_frames/fake_source.rs:101` (allow without a reason).

## Decisions
- Entitlement token loss (failure 3 and the flake): #4819 made `redeemDeviceCode` apply the same `LocalAccountState`
  twice (directly, then in `bindAccountAndApply`). The daemon owns the buffers it is handed, so its copy shares
  `EntitlementRaw`/`RoomKey` with the caller (account deletion zeroes them, `account_delete_test.go`), and the
  second call zeroed the token it was applying. `setLocalAccountState` now skips zeroing buffers the new state
  shares (`sharesBytes`); the `prev != st` pointer check it replaces could never match the daemon's copy.
- `allowRelayUplinks` no longer returns false under the deletion hold: it answers whether a node is meant to have
  uplinks, and `startUplinks` keeps enforcing the hold under `relaysMu` (halting `account-deleted`; with #4819's line
  that branch was dead and a held node reported `anonymous`). `redialUplinks` skips halted slots and entitlement
  refresh checks the hold.
- `setDirect` forgets relay winners only when direct turns on from off, as its doc comment and #4702's test state.
  Relay winners only drop pathrace's 100 ms direct head start; the sleep/wake forget in `wake.go` from #4819 stays.
- #4819's remote-delete guard (refuse to wipe an entitled account without a login URL) is kept; the lifecycle test
  fixture now signs in with a login service, as a real sign-in does, and asserts the remote delete ran.
- Rust: `HelperProc.pid` is `cfg(unix)`, `end_tree` consumes `child` on other targets, and `FakePreviewWiring`
  names `from_env`'s return type instead of the `clippy::type_complexity` allow.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_dot3_pen_daemon_tests | dot3 hotfix thread | Pen daemon + Windows lint | see PR (2026-12-09) |

## Verification Proofs
On the branch tip:
- `cd pen && go test -count=1 ./...` -> every package ok.
- `go test -race -count=5 ./internal/daemon -run '<the five tests>'` -> 25/25 PASS.
- Two-step login test binary, 20 runs -> 0 failures (base: 8/20).
- `gofmt -l .` -> empty; `GOOS=windows|darwin|linux go vet ./...` -> exit 0.
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings; `cargo fmt --check` -> clean.

NOT RUN: Windows clippy locally (`ring` needs the MSVC headers `cargo-xwin` provides; the lane machine has no
`cargo-xwin`). The next `CI lane=full` Windows cross-lint job is the proof.

## Open Gaps
- Confirm `Windows cross-lint` and `Pen (Go)` on the next `CI lane=full` run after this lands.
