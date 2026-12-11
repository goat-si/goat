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

- Pen: the CI failure is a test synchronization race. The renewal redials at once only a slot the node does not
  count as up, which is the designed "dial now with the new token" path. Fix: wait for `uplinksRenewedTo(tokA)`
  (every slot up on the node's side and dialed with `tokA`) before the refresh, the same wait the sibling
  supersede test already uses. Production code unchanged.
- goat2-phone: gate `has_cached_sidecar_caps` with `#[cfg(all(test, unix))]`, the gate of its only caller.
  Test-only code, no behavior change.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-pen-uplinkrenew-and-phone-win-lint` | ci:full fix lane | both fixes | landed `e43b4b1599` (#5250, 2026-12-11) |
| `goat2_fix-pen-uplinkrenew-startup-event` | ci:full fix lane | review P2: startup event | see PR (2026-12-11) |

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

- The next `ci:full` on `goat2` confirms both jobs.
- Production edge (review P2, pre-existing, not fixed here): `renewUplinksRun` redials every slot it does not see up
  (`pen/internal/daemon/uplink_renew.go:98`). A slot the relay already authenticated but the node has not yet marked
  up, or one whose state changes between that check and `Redial`, is interrupted on that relay while another relay
  may be renewing. The window is the moment between a relay checking the answer and `OnState(true)`; a fix would
  skip a slot whose socket has already answered the challenge.

## 2026-12-11 follow-up: startup event (review P2)

Independent review (Codex gpt-6.1-terra, high) of #5250 found P0: 0, P1: 0, and one P2 in the same test: the
relaytest `OnUplink` hook closes the `WaitOnline` channel before it queues the uplink event, so `DrainUplinks`
can run before the startup event arrives and the hold-window `NextUplink` on relay 2 then reads it as a redial.
Fix on `goat2_fix-pen-uplinkrenew-startup-event`: the test takes each relay's startup event with `NextUplink`
in place of `WaitOnline`.

- Observed: a throwaway probe (not committed) delaying the hook's enqueue by 600 ms and the node's answer to the
  second relay by 200 ms failed the base test 2 of 4 runs at the line 224 fatal with no redial logged; with the
  fix, 8 of 8 probe runs pass.
- Observed: `go test -race -count=50` of the test, `go test -race ./internal/daemon/`, `gofmt -l` and `go vet`: clean.
- NOT RUN: a further independent review round (coordinator asked for none; the change is one test wait).
