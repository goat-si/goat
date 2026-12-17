# Pen host Rust C-2: native Windows CI job

## Goal

Coordinator item C-2 of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md): a native Windows CI job
that runs the `goat2-pen-*` crates and the host-switch tests, so lock interop, the user DACL, AF_UNIX framing and the
Go-oracle builds are proven on Windows itself instead of only cross-compiled.

## Baseline & Audit Evidence

Baseline `271fa28560` (origin/goat2, Phase 1 P1-0 to P1-E merged).

- Observed: `Windows unit tests` (`.github/workflows/ci.yml`) runs `--lib` of four engine crates only; `Fast Windows Rust
  check` and `Windows cross-lint` compile for `x86_64-pc-windows-msvc` without running anything.
- Observed: the Go-backed tests (`crates/goat2-pen-proto/tests/proto_go_initiator.rs:42`,
  `crates/goat2-pen-store/tests/state_go_interop.rs:51`, `crates/goat2-pen-cli/tests/oracle.rs:18`) build Go from this checkout; `oracle.rs` also runs `pen/scripts/devsrc.sh` through
  `sh` (tar, perl, find, grep). `crates/goat2-pen-net/tests/net_go_relay.rs:5`, `crates/goat2-pen-net/tests/net_timers.rs:5` and
  `crates/goat2-pen-cli/tests/control.rs:1` are `#![cfg(unix)]`; `crates/goat2-pen-discovery/tests/discovery_live.rs:122` is `#[ignore]`.
- Observed (run 50177425205 on `3ffaa79fc6`): `Windows cross-lint` was already red on the base: clippy
  `collapsible_if` in the Windows-only `GetAdaptersAddresses` loop of `crates/goat2-pen-discovery/src/mdns/source.rs`.
- Observed (same run): on windows-2025 `t2_go_oracle` failed with `devsrc.sh: a goat2-pen text survived the rewrite`:
  Git sh reads the backslashes of a native path inside `find -path "$dst/install/*"` as escapes, so the `install/`
  templates were never rewritten (found first by the review, then reproduced by CI).

## Decisions

- A new job `windows-pen-tests` ("Windows Pen tests") beside `windows-tests`, which stays unchanged. Same dispatch
  paths (`lane=full`, `lane=rust`, `lane=windows`); added to `Cross-platform`, so a release needs it green.
- Go from `pen/go.mod` through `actions/setup-go` (the image's own Go may differ); `sh`, `tar`, `perl` from the
  image's Git for Windows, checked before the tests run.
- Every test target of the five crates; the switch tests through libtest filters, one filter per run with an
  "at least one passed" guard each (libtest ORs filters): goat2-mesh `pen::impl_select`, `pen::control`,
  `pen::snapshot`; goat2-host-mesh `pen_dial`, `pen_node`, `pen_links::transport::impl_tests`.
- `oracle.rs` hands forward-slash paths to sh on Windows (test-only). The clippy fix in `source.rs` is
  behaviour-preserving and lets `Cross-platform` go green.
- Branches that change these crates get the native run with `gh workflow run ci.yml --ref <branch> -f lane=windows`;
  no new PR label.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_pen-c2-windows-ci` | coordinator C-2 thread | this entry, `ci.yml`, `RELEASE.md`, `oracle.rs`, `source.rs` | `5976f082b8` tested by CI, `cb62f0c049` reviewed (2026-12-18) |

## Verification Proofs

- On `5976f082b8`: `actionlint .github/workflows/ci.yml` -> 0 errors; `git diff --check` clean; `node scripts/check-discipline.ts origin/goat2`
  -> 0 findings; `cargo fmt --check -p goat2-pen-cli -p goat2-pen-discovery` clean.
- macOS, on `5976f082b8`: `cargo test --locked -p goat2-pen-cli --test oracle` -> 1 passed (the Unix path of the oracle is unchanged).
- Run 50177425205 (`3ffaa79fc6`, windows-2025): every Pen test target passed except `t2_go_oracle` (above), including
  `state_go_interop` 4/4 (Go <-> Rust lock interop, home round trips) and `proto_go_initiator` 8/8; goat2-mesh switch
  filters 51 passed, goat2-host-mesh 19 passed; `Windows unit tests` green.
- Run 50178821838 (`5976f082b8`, the fixes; subsequent commits change only devlog documentation): `Windows Pen tests` success, every
  Pen test target green including `t2_go_oracle`; per filter: `pen::impl_select` 5, `pen::control` 34, `pen::snapshot` 12,
  `pen_dial` 3 (1 ignored: the by-hand e2e), `pen_node` 16, `pen_links::transport::impl_tests` 2 passed.
  `Windows cross-lint` and `Windows unit tests` success.

NOT RUN: a `lane=full` run (the `Cross-platform` aggregate itself runs only on `lane=full`/`lane=rust`); the ignored live
tests (multicast discovery, `pen_dial` e2e nodes); a run on a Windows lane machine (the windows-2025 runs above are the proof).

## Open Gaps

1. The Rust-selected AF_UNIX `connect_with(..., PenImpl::Rust)` socket tests in `goat2-mesh` and the `pen_dial` impl
   tests are `#[cfg(unix)]`; Windows runs the in-memory switch checks and the default socket tests. Windows twins of
   those socket tests belong to the owning lane (P2-A, once the Rust daemon exists).
2. Go vet/test and the PowerShell install checks on native Windows (GOAT 1 `goat-ci.yml` runs them) stay outside C-2.
