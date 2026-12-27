# Pen Go retirement, Phase 4c Part 2: the Rust tests run without Go

Work class C4 (security and protocol tests). Baseline: goat2 `2b747c0bf5`. Branch `feat/pen-go-retirement-4c-part2-tests`.
Checklist: `docs/design/devlog/2026-12-23-rust-pen-default-go-fallback.md`, "Phase 4c checklist".

## Problem

About 35 Rust test files built `pen/` with `go` or ran its login service, relay, phone and state helpers. `pen/` cannot be deleted while
they do. They are also where the Rust Pen is held to what Go does, so removing Go must not remove that comparison.

## Rules used

1. Where a test compared Rust with Go, Go's answer is recorded and Rust is compared with the recording. A second Rust process never
   stands in for Go as the expected value.
2. Where Go was only the other end of a connection (a relay, a login service, a phone), a Rust peer takes its place and every
   assertion stays.
3. Each recording was made with the original Go harness before the test was changed, and repeated until it was the same bytes. A
   recording commit comes before the commit that removes Go, so the recorder can be read and run from history.
4. A recording is tied to its input (flags, or a digest of the case), so a changed scenario cannot use an old answer.

## What changed

| Crate | Go was | Now |
|---|---|---|
| `goat2-pen-testkit` (new, dev-dependency only) | | The login service of `pen/internal/logintest`, the reference phone responder, a phone that sends any payload line, and the path of this checkout's `goat2-pen-rust` |
| `goat2-pen-proto` | the initiator child | 28 recorded sessions, replayed with fixed responder keys |
| `goat2-pen-net` | the relay child | `goat2-pen-rust relay serve --plain` |
| `goat2-pen-relay` | the relay and an overlaid `go test` | recorded transcripts and answers |
| `goat2-pen-store` | the CLI and a state helper | recorded files, output and refusals; a lock peer with Go's own system calls |
| `goat2-pen-discovery` | a live multicast helper | recorded packets on the in-memory bus, run by default; the live test has a Rust peer and stays ignored |
| `goat2-pen-node` | relay, phone, joiner, dashboard, ssh and admission helpers | recordings and Rust peers |
| `goat2-pen-cli` | the whole CLI and daemon | recordings and Rust nodes |
| `goat2-mobile-transport`, `goat2-client-ffi` | the responder, daemon and relay | 12 recorded responder sessions and Rust peers |
| `goat2-host-mesh` | a hand-run dial test with a Go build | the same test on `goat2-pen-rust` |

`scripts/ci-select-rust-crates.py` selects the crates that use the test peers when a peer changes.

## Findings

- A Go toolchain older than `pen/go.mod` with `GOTOOLCHAIN=local` fails the build, which reads like a protocol failure. The
  recordings were made with Go 1.26.0.
- The phone handshake of the initiator closes right after its confirmation when it sends no records, so a service could miss its identity
  line. The Rust phone stays open until the service has reported that line.
- Go writes some lists from maps (an earlier-form `offers.json`, mesh members, streams closed with a tunnel). They are recorded sorted
  and compared as sets, as the tests already did.
- The account snapshot of `g2b_accounts.rs` could be taken before a peer's version was saved. The test now waits for the file. The file
  list it compares is unchanged.
- The tunnel model of `p3b_go_parity.rs` used to follow real time as Go did. Its clock now stands still, and it gives Go's recorded
  events.
- The identities in the recordings (`signSeed`, `noisePriv`) were made for these tests in empty temporary homes, like those in
  `pen/conformance-vectors/host/testdata/state`. No real node uses them.
- `join` in `goat2-pen-rust` still needs a running daemon, so the hand-run dial test starts node b first.

## Review

Two rounds by an independent reviewer (`gpt-6.1-terra`, xhigh, read-only).

Round 1 (`212acb70b8`) found checks that had become weaker. Fixed in `test(pen): tie Go's answers to their inputs and check what Rust
writes`: the pairing code is computed apart from the node's code, the offers file Rust leaves is compared with one a Go daemon opened,
signatures of a new home are verified apart from the store, answers are stored with their requests, relay transcripts carry a digest
of the scenario's code, and list lengths are asserted.

Round 2 (`0c4d5cd2f0`) confirmed those fixes and raised three points.

1. The files Rust leaves in an account home were not compared with the ones Go reopened. Fixed in `test(pen): hold Rust's account files
   against the ones Go reopened`. This fix was not reviewed again.
2. Identity keys in fixtures. Kept, for the reason under Findings.
3. The rollback test starts no Go. Kept: it requires the exact files that Go opened when it was recorded, so any other home fails.

## Effect on Part 1

These tests state what `login`, `join` and `up` do today and change with Part 1: `found_without_a_daemon_founds_the_mesh_then_says_how_to_start_one`
and `a_go_daemon_is_refused_before_it_gets_a_request` in `login_tests.rs`, `a_go_service_is_never_stopped_or_run_beside` in
`up_service.rs`, and `login_and_logout_against_recorded_go` in `p2g_login_diff.rs`. `crates/goat2-host/tests/seam_contracts.rs` still
runs `go`. Part 1 owns it.

## Verification

Linux, with a `go` that exits 127 first in `PATH` and counts its calls.

- `cargo test --no-fail-fast` for the eleven crates in the table, at `0c4d5cd2f0`: 2,954 passed, 0 failed, 7 ignored. No call of `go`.
- After the round 2 fix, `cargo test --no-fail-fast -p goat2-pen-cli`: 172 passed, 0 failed, 0 ignored. No call of `go`.
- `cargo clippy --all-targets -- -D warnings` for the same crates, `cargo fmt --all -- --check`, `node scripts/check-discipline.ts`,
  `python3 scripts/check-layers.py --manifests` and `git diff --check`: clean.
- The two ignored discovery tests and the ignored dial test, run by hand: passed.
- Each recording was repeated with Go 1.26.0 and came out the same bytes. A changed recording made its test fail in each suite tried.

NOT RUN: macOS and Windows. The Windows half of `crates/goat2-pen-store/tests/lock_peer/mod.rs` (`LockFileEx`) has not been compiled.
NOT RUN: the workspace suite, and tests of crates that only depend on the changed ones.
NOT RUN: `scripts/disk-preflight.sh` refused this machine because kache and the OpenSSL headers are missing. The targeted builds ran
with plain `rustc` and over 170 GB free.
