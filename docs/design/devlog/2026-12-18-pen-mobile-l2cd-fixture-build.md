# Pen mobile: the L2-CD fixture test compiles again over the phone oracle

## Problem
On `origin/goat2` `c664496e1c`, `cd pen && go test ./mobile/...` (and the test compile that `build-pen-mobile.sh` runs first)
failed with `pen/mobile/svc_l2cd_fixture_test.go:111: undefined: offlineHeader`, `:130: undefined: offlineDownlinkInfo` and
20 more. #6243 (L2-CD-core) added the fixture test against `pen/mobile`'s own offline envelope code; #6252 (L3-C) then moved
that code into `pen/internal/phoneoracle` with exported names, and both merged.

## Decision
The fixture test checks two layers. Its stateful part (`SleepIngressQueue` state, the `OfflineOutbox` sealed state, leases,
tombstones) only exists in `pen/mobile` and goes away with it in L3-B, so the file stays there. Its host-side helpers
(seal a downlink, open an approval) reimplemented the envelope with the constants that moved. Those helpers now live in
the oracle as `SealOfflineDownlink` and `OpenOfflineUplink` (`pen/internal/phoneoracle/offline_host.go`, mirroring
`crates/goat2-host-mesh` `offline_trust::envelope::seal_downlink` and `open_uplink`), and the fixture calls them.

The oracle also gets `svc_l2cd_test.go`: the Rust core's `rust_vectors.json` sleep envelopes (v1, v2 with sender) and offline
envelopes (message, key grant, approval) open there without `pen/mobile`, so the Go check of the Rust wire forms outlives
L3-B; the committed `go_vectors.json` stays the Rust tests' Go fixture. No non-test file under `pen/mobile` changed, so the
gomobile surface is unchanged.

## Proofs
- Fail first on `c664496e1c`: `go test -count=1 ./mobile/...` stopped at the build with the undefined names above.
- Mutation: `SealOfflineDownlink` deriving its key with the uplink info string failed both
  `TestTheHostSideRoundTripsWithThePhoneSide` and the `pen/mobile` writer (`go opens its own downlink`); reverted.
- Writer path: `GOAT_SVC_L2CD_WRITE=1 go test -run TestSvcL2CDWriteGoVectors ./mobile/` regenerated `go_vectors.json` through
  the oracle's host side, and `cargo test -p goat2-mobile-transport --test svc_l2cd_go_interop` passed 7 of 7 on it; the
  committed file was then restored unchanged.
- Gates on the PR head: see the PR body.

## Review
- Round 1, Codex `gpt-6.3-astra` (high, default tier), exact head `3a12434380`: APPROVE, 0 P0 / 0 P1. The reviewer hid every
  `pen/mobile` Go file in a read-only overlay and the oracle and conformance tests still passed.
- Fixed forward before the PR opened: P3, `OpenOfflineUplink` now refuses an uplink key other than 32 bytes as the host
  crate's typed key does (31 and 33 bytes tested); P3, the oracle round-trips a key grant and refuses one whose header
  epoch was edited, so a grant is sealed outside the gated writer too.
