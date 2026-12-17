# Mobile Pen Phase 3 prep: L3-C, the Go phone oracle in `pen/internal/phoneoracle`

## Goal
Phase 3 (L3-B) deletes the Go phone bindings (`pen/mobile`, `apps/mobile/modules/goat-pen/go`). The Go checks of the
Rust phone transport must survive that: the conformance vectors, the daemon's phone tests and the Go responder the Rust
interop tests start. This lane moves the phone side of those checks into `pen/internal/phoneoracle`, a package that never
imports `pen/mobile`, while `pen/mobile` keeps building with an unchanged gomobile surface. Go and Rust test refactor only:
no edit under `apps/mobile/**` or `crates/goat2-mobile-transport/src/svc/**`.

## Audit (base `a14708785d`)
- Rust interop tests depend on Go only through `pen/internal/interoptest` (`pen_rust_to_go_interop.rs`, `pen_transport_ffi.rs`)
  and the `goat2-pen` binary (`pen_go_support/mod.rs` for `pen_go_interop.rs`); neither reached `pen/mobile`.
- Packages outside the bindings that imported `pen/mobile`: `pen/conformance-vectors` (`IdentityFromNoiseKey` for vector 05,
  `DirectAddrCache` for vector 06) and `pen/internal/daemon/phone_account_admit_test.go` (phone identity, dial, account phone
  admission, signed device login).
- Cross-language formats whose only Go copy lived in `pen/mobile`: the phone signing-seed derivation, the direct-candidate
  rules and the Go-to-Rust shared form, the account-phone exchange, the device sign-in check, the offline trust v3 envelope
  (pinned by `crates/goat2-host-mesh/src/offline_trust/interop_tests.rs`) and the sleep ingress envelope.

## What changed
- `pen/internal/phoneoracle`: `identity.go`, `direct.go`, `admit.go`, `login.go`, `offline.go`, `sleep.go` (the formats above, moved),
  `dial.go` (reference dialer: `OpenSecure`/`Dial`/`Pair` over `pathrace.OpenPathsFallback`, `StreamConn`), `responder.go` (the
  responder moved from `interoptest`, behaviour unchanged unless a test sets `InviteSecret` or `AccountPhone`).
- `pen/mobile` delegates to it (one Go copy while both exist). Error texts keep their `mobile:` prefix; the codec errors
  are the same values (`ErrOfflineEnvelopeInvalid = phoneoracle.ErrOfflineEnvelopeInvalid`, ...).
- `pen/internal/interoptest/main.go` is a thin command over `phoneoracle.Responder`; its flags and READY line are unchanged.
- `pen/conformance-vectors`: vector 05 uses `phoneoracle.IdentityFromNoiseKey`; vector 06 is checked against the phoneoracle
  rules. The checks of the Go cache itself (handoff through `DirectAddrCache`, Go rollback of a Rust-written file) moved to
  `pen/mobile/conformance_direct_hints_test.go` and go away with the cache in L3-B.
- `pen/internal/daemon/phone_account_admit_test.go` drives the daemon with the reference phone.
- `scripts/ci-select-rust-crates.py`: `pen/internal/phoneoracle/` and `pen/internal/interoptest/` select the phone crates.

## Proofs
- gomobile surface: `gobind -lang=go,java,objc ./mobile` before and after; the generated Java and Go trees are identical
  (`diff -r` empty). ObjC headers need `golang.org/x/mobile/bind` in the module and were not generated.
- Deletion: a copy of `pen/` without `mobile/` passes `go vet ./...`, `go build ./...`, `go test ./internal/phoneoracle/...
  ./conformance-vectors/...`, the daemon phone tests, and builds `./internal/interoptest` and `goat2-pen`.
  `TestTheOracleAndItsConsumersDoNotNeedThePhoneBindings` keeps that true (`go list -deps -test`).
- Mutations, each caught by the named test and reverted: a blank `pen/mobile` import in conformance-vectors (independence
  test), `SharedDirect` also sharing `wss://` (both vector 06 checks), the seed domain `v1` to `v2` (vector 05 in both
  packages), `refuse-unregistered` answering `unlisted` (refusal test), the SAS comparison disabled (admission test).
- `go test ./mobile/...`, `goat-pen/go` `go vet ./... && go test ./...`, and the Rust interop tests: see the PR body for the
  exact head and results.

## Known, not from this lane
- `TestServiceDialEndsWhenTheDaemonStopsUnderBackpressure` (`pen/internal/daemon`) fails on this Mac on the untouched base
  `a14708785d` too ("the writer never got going"), 2 of 2 runs.

## Left for L3-B
- Delete `pen/mobile` (with `conformance_direct_hints_test.go`) and `goat-pen/go`; nothing else in `pen/` needs editing.
- Rust doc comments that cite `pen/mobile/*.go` line ranges (for example `goat2-mobile-transport` `pen/identity.rs`,
  `goat2-host-mesh` `offline_trust/envelope.rs`) should then point at `pen/internal/phoneoracle`.

## Review
- Round 1, Codex `gpt-6.3-astra` (high, default tier), exact head `2a1624519d`: APPROVE, 0 P0 / 0 P1. The reviewer also built
  both packages for iOS and Android arm64, ran the oracle with `-race`, diffed `gobind -lang=go,java,objc` output of the app
  module (identical) and replayed the base daemon tests against the head.
- Fixed forward: P2, the daemon test no longer decodes `MembersJSON`, so `pen/mobile/signin_result_test.go` pins the
  bindings' wrapper (members named and given this build's relays, unusable members dropped, `null` without a mesh, another
  phone's assertion refused); P3, `interoptest` prints a serve error again (`Responder.ServeError`).
- Accepted: P3, gobind exposes setters for exported vars, so an app that reassigned `ErrSleepEnvelopeInvalid` (or another
  re-exported sentinel) would no longer match what the codec returns. No caller does; the sentinels are not meant to be set.
