# Pen uplink renewal test race and goat2-phone Windows dead code

## Goal

Make the two failures of the full CI run on `goat2` at `5df35ee5020` (run 48734362161) pass, without
changing product behavior: `Windows cross-lint` (job 149811058758) and `Pen (Go)` (job 149811058694).

## Baseline & Audit Evidence

Branch `goat2_fix-pen-uplinkrenew-and-phone-win-lint`, cut from `origin/goat2` at `741584ee3a`.

- Windows cross-lint (reported by the CI log): `method has_cached_sidecar_caps is never used` at
  `crates/goat2-phone/src/adapter/state.rs:79` in the `lib test` build. Inferred from code: the method was gated
  `#[cfg(test)]`, and its only caller is `crates/goat2-phone/src/adapter_input_tests.rs`, a module that
  `crates/goat2-phone/src/lib.rs` compiles under `#[cfg(all(test, unix))]`. On Windows the test build keeps the
  method and drops its caller.
- Pen (reported by the CI log): `TestAllowedEntitlementRefreshRenewsUplinksOneRelayAtATimeWithoutGoingOffline`
  failed at `pen/internal/daemon/uplink_renew_test.go:221` right after relay 2's uplink logged
  `uplink: redialing at once`. Inferred from code: a relay counts the node online once it has checked the challenge
  answer (`relaytest` `WaitOnline`), while the node marks that slot `up` only afterwards, in `OnState(true)`
  (`pen/internal/relay/uplink.go` `runOnce`). `renewUplinksRun` (`pen/internal/daemon/uplink_renew.go:98`)
  redials at once every slot it does not see `up`. The test waited for `status().Uplink == "up"`, which
  `uplinkState` reports as soon as any one slot is up, so a refresh could start while relay 2's slot was
  still `connecting` on the node's side and get redialed.
- Observed: a throwaway probe (not committed) that held `OnState(true)` for 500 ms on the first dial to the
  second relay made the base test fail deterministically with the CI's two lines (`redialing at once` on relay 2,
  then the line 221 fatal). Plain stress did not reproduce on this machine: the base test binary passed 4 x 50 runs
  under `-race` with every core busy.

## Decisions

- Pen: test synchronization race, not a production race. Renewal still goes one relay at a time; the redial hits
  only a slot the node does not count as up, which is the designed "dial now with the new token" path. Fix: wait
  for `uplinksRenewedTo(tokA)` (every slot up on the node's side and dialed with `tokA`) before the refresh,
  the same wait the sibling supersede test already uses. Production code unchanged.
- goat2-phone: gate `has_cached_sidecar_caps` with `#[cfg(all(test, unix))]`, the gate of its only caller.
  Test-only code, no behavior change.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-pen-uplinkrenew-and-phone-win-lint` | ci:full fix lane | both fixes | see PR (2026-12-11) |

## Verification Proofs

On the branch (Linux, 2026-12-11):

- Probe on the fixed test: 6 separate `-race -count=1` runs, each with the delayed slot: all `ok` (base: `FAIL` at :221).
- `go test -race -count=50 -run TestAllowedEntitlementRefreshRenewsUplinksOneRelayAtATimeWithoutGoingOffline`, 4 copies
  in parallel with every core busy: 200/200 pass.
- `go vet ./...` and `go test -race ./...` in `pen`: clean, every package `ok`.
- `cargo fmt --check`, `cargo clippy -p goat2-phone --all-targets -- -D warnings`, `cargo test -p goat2-phone`: pass.
- NOT RUN: clippy for `x86_64-pc-windows-msvc` (no Windows std or xwin on the Linux lane machine; adding a
  target is owner-only). Checked by cfg reading instead; the next full CI run covers it.

## Open Gaps

None known. The next `ci:full` on `goat2` confirms both jobs.
