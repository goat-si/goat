# PART_HOT W3-2: split goat2-host-engines engine/acp.rs

## Goal
Split the largest production file in `crates/goat2-host-engines/src`, `engine/acp.rs` (3361 lines),
into cohesive private submodules of at most 1000 lines each, with zero behavior change and every
existing `crate::engine::acp::<name>` path unchanged.

## Baseline & Audit Evidence
- Baseline `origin/goat2` at `50f8eddc55` (2026-12-09). Observed: `engine/acp.rs` 3361 lines,
  `engine/fake.rs` 2395, `providers/usage_ledger/scanner.rs` 2100 (`usage_ledger/tests.rs` is a test file).
- Observed: the ratchet counts production files only (`scripts/lib/ratchet-source.ts`
  `isProductionRust`: `tests.rs` and `tests/` are excluded).
- Observed: `engine/acp.rs` sections: built-in driver factories and live configs, registry catalog and
  `RegistrySource`, `RegistryAgentEngine`, the launch session wrapper, host helpers, a 1200-line test module.

## Decisions
- One file (`engine/acp.rs`) this slice; `engine/fake.rs` stays for a later slice to keep review small.
- Layout: `acp/mod.rs` (docs, shared imports, constants, `lock`, host helpers, `pub use` re-exports),
  `builtin.rs`, `registry.rs`, `registry_engine.rs`, `session.rs`, `tests/mod.rs`, `tests/factories.rs`.
  Children take the shared imports with `use super::*`; `mod.rs` re-exports with `pub use child::*`.
- Items, fields and methods used across the new files are widened to `pub(super)` only (visible inside
  `engine::acp`); the set was taken from the compiler's privacy errors on the first push.
- Test bodies were moved verbatim and re-indented by rustfmt (string literals untouched).
- `scripts/ratchets.json` is not edited (lane rule); the measured count drops 219 -> 218.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part_hot_w3_2_host_engines_acp` | PART_HOT W3-2 lane | split `engine/acp.rs` | see branch tip (2026-12-09) |

## Verification Proofs
- Local, on the split: whitespace-stripped line multiset of old vs new differs only by module docs,
  `use super::*`/`mod`/`pub use` lines and two rustfmt line joins; raw and multi-line string literals identical.
- Local: `cargo fmt --all --check` rc 0; `pnpm check:ratchets` pass (`rust-file-lines-over-1000` 218/219);
  `python3 scripts/v1-lift.py --check` 0 problems; `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.
- Reported by a Linux peer build runner on `3ff400eb72`: `cargo check -p goat2-host-engines --all-targets --locked` ok;
  `cargo clippy -p goat2-host-engines --tests --locked -- -D warnings` ok;
  `cargo test -p goat2-host-engines --locked` 147 + 1 passed, 0 failed;
  `cargo check --workspace --all-targets --locked` ok; `cargo fmt --all --check` rc 0.
- Reported by an independent Codex gpt-6.1-terra xhigh review on `3ff400eb72`: P0/P1 none, P2/P3 none.
- NOT RUN: macOS/Windows builds (pure module move, no cfg-specific code changed); full CI lane.

## Open Gaps
- `engine/fake.rs` (2395) and `providers/usage_ledger/scanner.rs` (2100) remain over 1000 lines: next W3 slices.
