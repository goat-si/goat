# Pen host Rust migration, P1-0: scaffold for lanes P1-A to P1-E

## Goal

Land the one shared PR that the five parallel Phase 1 lanes build on, exactly as the `P1-0` section of
[the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) describes. It adds five crates with their
manifests, layers and every third-party dependency the lanes need, so `Cargo.lock` changes once. It also adds
`src/lib.rs` module lists with owner-doc stub files, the working `goat2-pen-proto` facade, the Go `host` vector package
with its single `-update-host-vectors` flag, and the CI crate mapping. It adds no binary and changes no host code. Once
it merges, P1-A to P1-E branch from `goat2` and work in disjoint files.

Class: C3 (shared manifests, lockfile, layer rules and the CI selector; no protocol or runtime behaviour).

## Baseline & Audit Evidence

Baseline: `goat2` at `16e0c3e109` (#6274, the Phase 0 blueprint), 2026-12-18.

- Observed: `goat2-mobile-transport` exposes `pub mod` `identity`, `login`, `noise`, `stream`, `wire`
  (`crates/goat2-mobile-transport/src/pen/mod.rs`), and `goat2-client-ffi` already depends on it with
  `default-features = false` (`crates/goat2-client-ffi/Cargo.toml:38`).
- Observed: every third-party crate the five manifests name is already in `Cargo.lock` at the version they request, so
  the lockfile diff is the five new `[[package]]` entries only (107 added lines, no other line changed).
- Observed: `crates/goat2-mobile-transport/src/pen/wire.rs:665-666` embeds `pen/internal/relays/{release,dev}.txt`
  with `include_str!`, but `scripts/ci-select-rust-crates.py` mapped `pen/internal/relays/` only through the `pen/`
  catch-all (host crates). The facade embeds the same files, so this PR maps the path to the phone crates and
  `goat2-pen-proto` as well.
- Observed: on the base, `cargo tree --workspace -e features -i quinn` already lists `goat2-client-ffi` under the
  `goat2-mobile-transport` package node, although it disables default features: Cargo unifies features across the
  workspace. See "Decisions" for what that means for the blueprint's `quinn` gate.

## Decisions

- **Crates and layers** (blueprint "Target architecture"): `goat2-pen-proto` layer 1, `goat2-pen-store`,
  `goat2-pen-net`, `goat2-pen-discovery` layer 2, `goat2-pen-cli` layer 4. All five are in
  `[workspace.dependencies]` of the root `Cargo.toml`; membership comes from the existing `crates/*` glob. No crate
  depends on `goat2-host*` (D10). Each crate dev-depends on `goat2-engine-api` (layer 0) for
  `scrub_host_runtime_env`, because every lane's live tests start a Go child (AGENTS.md self-hosting rule, D8).
- **Facade** (D3): `goat2-pen-proto/src/lib.rs` holds `pub mod pen { pub use goat2_mobile_transport::pen::{identity,
  login, noise, stream, wire}; }` and the root aliases. `tests/facade.rs` derives a node identity from
  `pen/protocol/vectors/identity.json` through both paths and compares sign and noise keys, node id and fingerprint
  with Go's values. That test belongs to P1-0; P1-A owns `tests/proto_*.rs`.
- **Module lists** (P1-0 owns every `lib.rs`; lanes never edit them). Each module file holds only a doc comment
  naming its lane and the Go files it ports:

  | Crate | Modules | Owner |
  |---|---|---|
  | `goat2-pen-proto` | `challenge`, `control`, `node_identity`, `pq`, `renewal`, `responder`, `tokens` | P1-A |
  | `goat2-pen-proto` | `strictjson`, `mesh` (`mesh/mod.rs`) | P1-B |
  | `goat2-pen-store` | `account_state` (D7a), `atomic`, `config`, `dirs`, `forgets`, `identity`, `lock`, `mesh_file`, `offers`, `pending`, `pq_marker`, `versions` | P1-B |
  | `goat2-pen-net` | `clock`, `conn`, `direct`, `limits` (the constants table), `pathrace::{plan, runtime}`, `socket`, `splice`, `traffic`, `tunnels`, `uplink` | P1-D |
  | `goat2-pen-discovery` | `directaddrs`, `magicdns`, `mdns` | P1-E |
  | `goat2-pen-cli` | `channel`, `control_client`, `pq_flag`, `usage`, `verbs` | P1-C |

- **Binaries**: the blueprint gives P1-0 no binary and gives P1-C both. P1-C adds `src/bin/goat2-pen-rust.rs` and
  `src/bin/goat2-dev-pen-rust.rs`; Cargo names a `src/bin/<name>.rs` target after its file, so the manifest needs no
  edit and the names cannot become `goat2-pen-rs` (the phone library). The manifest and `lib.rs` record this.
- **Go vector package**: `pen/conformance-vectors/host/doc.go` (package `host`, test-only, imported by nothing) and
  `flags_test.go` with the one `-update-host-vectors` flag. `doc.go` lists each lane's files and asks lanes to
  prefix package-level names with their area, so two lanes' helpers cannot collide. No Go production code changes (D4).
- **CI mapping** (`scripts/ci-select-rust-crates.py`): each `pen/internal/<pkg>/` selects every crate that ports a
  part of it, plus `goat2-pen-cli` for Go compiled into the oracle binary its harness runs (D8). `relay` adds proto
  (the uplink challenge answer); `daemon` adds proto (control types, admission dispatch) and store (pending, forgets,
  versions); `cli` adds proto and store (`pqflag.go`: PQ policy and its saved marker). `relayserver` and `daemon`
  also select `goat2-pen-net`, whose tests run a Go relay and daemon. `pen/conformance-vectors/` adds proto and net
  (vectors 01-05). `pen/protocol/` adds proto, store and net. The `pen/` catch-all adds `goat2-pen-cli`.
  `pen/conformance-vectors/host/` selects only proto, store, net and discovery: the phone and host crates read none of
  its files. Every path keeps every crate it selected before; the new crates land in the `core` test shard
  automatically (`scripts/ci-rust-tests.sh` `family()`).
- **The `quinn` gate as written cannot hold under feature unification.** The blueprint asks that
  `cargo tree --workspace -e features -i quinn` match the base. Because Cargo unifies features across the workspace,
  any dependent of `goat2-mobile-transport` appears under its package node, as `goat2-client-ffi` does on the base.
  So the new crates appear there too, and in no other place. The check that answers the gate's question
  passes: with the five crates excluded the inverse tree is byte-identical to the base, none of the five reaches a
  `goat2-mobile-transport` `default` or `quic` feature, and each crate resolved on its own has no `quinn`
  (Verification Proofs).

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/06e6a927` | P1-0 scaffold thread | this entry, the five crates, root manifest and lock, the Go `host` package, the CI selector | see PR (2026-12-18) |

## Verification Proofs

On the P1-0 branch, base `16e0c3e109` (the PR carries the exact head):

- `cargo fmt --all -- --check` -> exit 0.
- For each of the five crates, `cargo check --locked --all-targets -p <crate>` and
  `cargo clippy --locked --all-targets -p <crate> -- -D warnings` -> exit 0, no warnings.
- `cargo test --locked -p goat2-pen-proto -p goat2-pen-store -p goat2-pen-net -p goat2-pen-discovery -p goat2-pen-cli`
  -> exit 0; `facade::node_identity_through_both_facade_paths_matches_the_go_vector ... ok`, every other target 0 tests.
- `python3 scripts/check-layers.py --manifests` and `cargo metadata --format-version 1 --no-deps --locked |
  python3 scripts/check-layers.py` -> `check-layers: ok, 72 crates, 0 without a layer, 0 layer violations` (both).
- `cargo tree --locked -p goat2-pen-proto -e features` -> no `quinn`; `cargo tree --locked -p <crate> -e all` -> no
  `quinn` for each of the five; `cargo tree --locked -p <crate> -e normal,build,dev` -> no `goat2-host*` for each.
- `cargo tree --locked --workspace --exclude <the five> -e features -i quinn` -> identical to the base output.
- `cargo tree --locked --target x86_64-pc-windows-msvc|aarch64-apple-darwin -p <crate> -e features` -> resolves for
  each crate (the Windows-only `windows-sys` features exist).
- `cd pen && go vet ./conformance-vectors/host/... && go test -count=1 ./conformance-vectors/host/...` -> `ok ... [no
  tests to run]`; `gofmt -l conformance-vectors/host` -> empty.
- `cargo tree --locked -p <crate> -e features -e normal` -> `rustls feature "tls12"` present for net, discovery, cli.
- `python3 scripts/ci-select-rust-crates.test.py` -> 31 tests OK. Against the base selector the new cases fail
  (23 failing subtests on the first version), so they test the mapping. `python3 scripts/ci-rust-tests.test.py` -> 9
  tests OK.
- `pnpm check:ratchets` -> exit 0. `git diff --check` -> clean. `node scripts/check-discipline.ts` on the commit: in
  the PR body.

NOT RUN: a native Windows or macOS build of the five crates (no such target on this Linux machine; the stubs hold no
code, and the target-specific dependencies resolve). NOT RUN: `ci:rust-test` and `ci:rust-full` (labels are the
coordinator's call for this PR).

## Review

Round 1, Codex `gpt-6.3-astra` (high, default tier), on `fcf1583b80`: CHANGES REQUESTED, 0 P0 and 1 P1, fixed:

- P1: net and discovery turned off `tokio-rustls` defaults without `tls12`, so a lane could not keep Go's TLS 1.2
  minimum (`pen/internal/magicdns/dial.go:176-178`) with frozen manifests. Both now enable `tls12`.
- P2 (fixed forward): `relay/`, `daemon/` and `cli/` did not select every crate porting part of them; now they do,
  with a test of the planned `core` shard command. P2 (fixed forward): `goat2-pen-proto` gains `url` and
  `unicode-general-category` for the mesh owner and login URL rules (`pen/internal/mesh/owner.go`, `record.go`).

The reviewer also confirmed: all 567 existing `pen/` paths keep their previous selections, the lock adds only the five
packages, forbidden paths are untouched, and the workspace `quinn` delta is the feature-unification one.

Round 2, same reviewer, on `26b7166f62`: APPROVE, 0 P0, 0 P1, 0 P2. It confirmed every round-1 fix (`tls12` in the
production graphs of net, discovery and cli for Linux, Windows and macOS targets, the shard commands of the four paths).
Its one P3, a stale lockfile line count, is fixed here.

## Open Gaps

1. Dispatch P1-A to P1-E on `goat2` once this PR lands (coordinator).
2. A new third-party dependency after P1-0 is a coordinator-approved exception: the lane that gets it merges `goat2`
   and regenerates the lock in its own PR (blueprint "P1-0 scaffold").
3. The blueprint's `quinn` gate text should name the excluded form used above; a docs fix by the blueprint owner.
- **TLS 1.2**: `goat2-pen-net` and `goat2-pen-discovery` enable `rustls`/`tokio-rustls` `tls12`, because Go's dials
  accept TLS 1.2 servers and the MagicDNS dial sets that minimum (`pen/internal/magicdns/dial.go:176-178`).
