# goat2-engine-codex: split engine.rs and probe.rs (Part 1 PART_HOT W3-2)

## Goal

Every Rust file in `crates/goat2-engine-codex/src` touched by this lane is at most 1000 lines, with no
behavior change and no break of any public or crate-visible path.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` at `2ded46dda8` (2026-12-09).
- Observed (`wc -l` on the baseline): files over 1000 lines were `probe.rs` 2855, `engine.rs` 3334,
  `auth.rs` 1639, `transport.rs` 1022 and `process.rs` 1018. This lane takes the two largest.
- Observed: the existing `engine/actor_*.rs` submodules import their parent with `use super::*`, so
  items moved out of `engine.rs` are imported back into it.

## Decisions

- `engine.rs` keeps the options, diagnostics sink and actor state types. Moved out:
  `engine/factory.rs` (factory, instance options and layout, launch), `engine/events.rs` (goal
  mapping, event redaction and turn retargeting), `engine/start.rs` (session start, external MCP
  filtering, skill roots, thread open), `engine/diagnostics.rs` and `engine/session.rs`
  (`CodexSession`, usage and goal reads). The `external_mcp_tests` module moved to its own file under the
  same module path.
- `probe.rs` keeps the probe entry points and discovery. Moved out: `probe/wire.rs` (answer shapes),
  `probe/models.rs` (model catalog and mapping), `probe/account.rs` (account status and base-URL
  routes), `probe/version.rs` (CLI version, start failures, binary resolution) and `probe/tests.rs`.
- Public and crate-visible items are re-exported with `pub use` / `pub(crate) use` at their original
  paths. Moved private items, and the fields and methods their parent needs, became `pub(super)`; the
  new modules are private, so the crate's external API is unchanged.
- Raw-string Python fixtures in the probe tests kept their exact indentation.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-codex-split` | W3-2 lane | `crates/goat2-engine-codex` split | see report (2026-12-09) |

## Verification Proofs

- Normalized line multiset comparison of the old files against the new set: differences are only
  module and import wiring, `pub(super)`, test-module braces and rustfmt rewrapping.
- Independent review (Codex `gpt-6.1-terra`, xhigh), combined plan audit and check: PASS, no findings.
- `cargo test -p goat2-engine-codex`, `cargo clippy -p goat2-engine-codex --tests -- -D warnings`,
  `cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`,
  `python3 scripts/v1-lift.py --check` and `node scripts/check-discipline.ts origin/goat2 HEAD`: results
  in the lane report.
- NOT RUN: macOS and Windows builds (this lane ran on Linux; fast CI covers Linux only).

## Open Gaps

- `auth.rs` (1639), `transport.rs` (1022) and `process.rs` (1018) are still over 1000 lines; a later
  slice can split them the same way.
