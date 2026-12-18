# Pen host Rust migration, X-1: extract the shared protocol modules into goat2-pen-proto

## Goal

Run gate X-1 of [the Phase 0 blueprint](./2026-12-18-pen-host-rust-migration-phase0.md) (D3, "Phase 2"): move the
phone transport's `identity`, `noise`, `wire`, `stream` and `login` files into `goat2-pen-proto`, replace the Phase 1
facade with the moved modules behind the same `pen` module and root aliases, flip the dependency and the layers, and
re-export the modules from `goat2-mobile-transport` so that no downstream file changes. The change is a pure move:
no protocol behaviour changes. The post-X-1 `SessionPayload` change (`assertion`, `tempWebGrant`) and the
non-canonical message 1 payload work of [P1-A](./2026-12-18-pen-host-rust-p1-a-proto.md) (P1-A-D3) come in separate PRs.

Class: C3 (moves shared types between crates, flips a layer edge, changes the lockfile and the CI selector; no runtime
behaviour).

## Baseline & Audit Evidence

Baseline: `goat2` at `617c185f19` (#6292, L2-E), 2026-12-18; P2-0 (#6298) and C-2 (#6297) merged before it.

- Observed: the five files import only each other (`crate::pen::identity`, `crate::pen::wire`) and third-party crates;
  none has `pub(crate)`, `pub(super)`, `#[macro_export]` or a `cfg(feature)` gate, so a `pub use` re-export keeps every
  `goat2_mobile_transport::pen::*` and `crate::pen::*` path valid. The only `cfg(test)` block is the relay list test
  inside `wire.rs`, which moves with it.
- Observed: of their third-party crates, `goat2-pen-proto` lacked only `chacha20poly1305` and `ml-kem`; both were in
  `Cargo.lock` already at the requested versions, so the lockfile diff is three entries in two workspace packages and no
  new package.
- Observed: after the move `goat2-mobile-transport` no longer uses `blake2`, `chacha20poly1305`, `data-encoding`,
  `ml-kem` or `x25519-dalek` in `src/` or `tests/`, so its manifest drops them (they stay in the phone library's graph
  through `goat2-pen-proto`; `apps/mobile/modules/goat-pen-rs/scripts/check-apple-deps.sh` reads the transitive tree).
- Observed: `apps/mobile/modules/goat-pen-rs/scripts/link-state.cjs` `FINGERPRINT_CRATES` lists every workspace crate the
  phone library links, and `link-state.test.ts` compares it with the normal dependencies of `goat2-client-ffi`. With the
  flip, `goat2-pen-proto` joins that set: without it the test fails and the release build's source fingerprint would
  miss the moved files.
- Observed: PR test shards run touched crates plus `PR_TEST_COMPANIONS`. Before X-1 an edit to `noise.rs` ran
  `goat2-mobile-transport` and `goat2-client-ffi`; after it the same edit touches only `goat2-pen-proto`.
- Preconditions: no open PR touched the eight X-1 paths (`gh pr list --state open` file lists on 2026-12-18), and the
  coordinator confirmed that L3-A stays inside `apps/mobile/**` and P2-A inside `crates/goat2-pen-node/**` and
  `crates/goat2-pen-cli/src/**`.

## Decisions

- X1-D1. The five files move with `git mv` to `crates/goat2-pen-proto/src/pen/` with no byte changed (`R100`). The same
  `src/pen/` depth keeps `crate::pen::*` imports and the `include_str!` of `pen/internal/relays/{release,dev}.txt` in
  `wire.rs` valid.
- X1-D2. `goat2-pen-proto/src/lib.rs` declares them as `pub mod pen { pub mod identity; ... }` and keeps the root aliases;
  `goat2-mobile-transport/src/pen/mod.rs` has `pub use goat2_pen_proto::pen::{identity, login, noise, stream, wire};`.
  No file in `src/svc/**`, `goat2-client-ffi`, `goat2-pen-rs` or `goat2-host-ws` changes.
- X1-D3. Layers (D3): `goat2-pen-proto` 1 -> 0 with `same_layer_deps = ["goat2-engine-api"]` (an existing dev-dependency of
  its live Go initiator tests, also layer 0); `goat2-mobile-transport` stays 0 with `same_layer_deps = ["goat2-pen-proto"]`.
  The root `Cargo.toml` already names both crates as workspace dependencies and carries no per-crate layer data, so it
  does not change.
- X1-D4. `link-state.cjs` gains `"crates/goat2-pen-proto"` in `FINGERPRINT_CRATES`: a build fingerprint list, not app
  runtime code. `apps/mobile/**` was outside this lane; the coordinator approved this one line and told L3-A it belongs
  to X-1.
- X1-D5. `scripts/ci-select-rust-crates.py` gets `PR_TEST_PATH_COMPANIONS`: an edit under
  `crates/goat2-pen-proto/src/pen/` also runs `goat2-mobile-transport` and `goat2-client-ffi` tests, which still pin the
  moved code, so the moved files keep the coverage they had. It is keyed on that folder so that the host-only modules and
  the host vector package (`pen/conformance-vectors/host/`, mapped to `goat2-pen-proto`) do not pull in the phone
  tests. The check set (with reverse dependencies) now adds the phone crates for any `goat2-pen-proto` change, as the
  dependency graph requires.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/9333a531` | X-1 extraction lane | this entry | see PR (2026-12-18) |

## Verification Proofs

On the branch head (see PR):

- `git diff -M --name-status origin/goat2` -> `R100` for all five files; the other changed paths are
  `Cargo.lock`, both crate manifests, `goat2-pen-proto/src/lib.rs`, `goat2-mobile-transport/src/pen/mod.rs`,
  `link-state.cjs`, the CI selector and its test, and this entry. No file under `src/svc/**`, `crates/goat2-client-ffi`,
  `apps/mobile/modules/goat-pen-rs/src` or `crates/goat2-host-ws` changed.
- `python3 scripts/check-layers.py --manifests` -> `check-layers: ok, 73 crates, 0 without a layer, 0 layer violations`
  (first run before X1-D3's `same_layer_deps`: 1 violation, the `goat2-engine-api` dev-dependency).
- `cargo tree --locked -p goat2-pen-proto -e features` -> no `quinn`, `goat2-mobile-transport` or `goat2-host*` line
  (base: one `goat2-mobile-transport` line). `cargo tree --locked --workspace -e features -i quinn` -> 29 lines against
  48 on the base: the `goat2-pen-*` crates no longer reach `quinn` through the phone crate; the other paths are unchanged.
- `python3 scripts/ci-select-rust-crates.test.py` -> 35 tests OK (one existing expectation updated for the new reverse
  dependencies; one new test for the path companion and the host-only modules).
- `pnpm exec vp test run --project unit modules/goat-pen-rs/scripts/link-state.test.ts` (in `apps/mobile`) -> 10 passed;
  with the new line removed, `fingerprints every workspace crate the FFI library is built from` fails on the missing
  `crates/goat2-pen-proto`.
- `git diff --check origin/goat2` -> clean.
