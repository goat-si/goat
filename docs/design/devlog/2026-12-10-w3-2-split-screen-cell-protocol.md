# PART_HOT W3-2: split goat2-screen-cell protocol.rs

## Goal
Bring `crates/goat2-screen-cell/src/protocol.rs` (3,743 lines, the only file in the crate over
1,000 lines) under 1,000 lines per file as private submodules, with no behavior, wire or
test-name change.

## Baseline & Audit Evidence
Baseline `origin/goat2` c8afc225ff. Observed sizes in `crates/goat2-screen-cell/src`:
`protocol.rs` 3,743, `isolation.rs` 809, `isolation/windows.rs` 660, `lib.rs` 575; nothing else
over 200. `protocol.rs` is a private module of the binary (`main.rs` calls `protocol::run` and
`protocol::selftest`), so it has no public paths to keep. It makes no `tracing` or `log` calls.
Only `docs/PROVENANCE.md` names the file (dated provenance records, left as is); no script or
ratchet names it.

## Decisions
- `protocol.rs` stays the module root (the `isolation.rs` style), so the `include_str!` preludes
  keep their paths. It keeps the constants, `OUTPUT_DEADLINE`, `CellMode`, `Limits`, the bridge and
  engine structs, `CellSources`, `run` and `selftest`.
- `protocol/transport.rs`: stdout and stdin framing (Unix poll path, Windows channel writer and
  reader). `protocol/engine.rs`: `impl Bridge`, goat path and kv key checks, `impl Engine`
  (its `freeze_intrinsics.js` include became `../freeze_intrinsics.js`, same file).
  `protocol/evaluate.rs`: cell sources, start, partial results and `evaluate`.
- Children `use super::*`; moved items are `pub(super)` and glob-imported back into `protocol`.
- Tests: `protocol/tests.rs` plus `protocol/cell_tests.rs` pulled in with `include!` inside
  `mod tests` (the `goat2-host-core` desk tests precedent), so every test keeps its
  `protocol::tests::<name>` path.
- Five moved test lines that put a guest `sleep()` into cell source carry a
  `discipline-allow: test-fixed-sleep` comment (they test the guest sleep API, not a child deadline).
- `scripts/ratchets.json` and `scripts/lib/ratchets.ts` untouched.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_w3-2-split-screen-cell | W3-2 lane | this split | see PR (2026-12-10), open |

## Verification Proofs
Observed on Linux: `cargo test -p goat2-screen-cell` all pass, and `cargo test -p goat2-screen-cell
-- --list` gives the same 177 test names before and after. Also clean: `cargo clippy -p goat2-screen-cell --tests -- -D warnings`,
`cargo fmt --all --check`, `cargo check --workspace --all-targets --locked`, rustdoc with broken
intra-doc links denied, `pnpm check:ratchets`, `python3 scripts/v1-lift.py --check` (0 problems),
`node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings). A normalized line comparison against
the original file shows only module and import lines, `pub(super)`, the `../` include path,
the allow comments and rustfmt rewraps.
NOT RUN: Windows and macOS builds (no cross target on the build host; the Windows-only
`not(unix)` paths were checked by reading), full CI (`scripts/ci-full.sh`).

## Open Gaps
None known.
