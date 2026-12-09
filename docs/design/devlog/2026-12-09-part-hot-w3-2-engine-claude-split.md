# PART_HOT W3-2: goat2-engine-claude items.rs and probe.rs split

## Goal

The two largest Rust files in `crates/goat2-engine-claude/src`, `items.rs` (2,778 lines) and `probe.rs`
(2,576 lines), are split into cohesive private submodules with zero behavior change: every file at or under
1,000 lines and every `pub` / `pub(crate)` item still reachable at `crate::items::*` and `crate::probe::*`.

## Baseline & Audit Evidence

- Baseline `f0baf26035` (goat2, 2026-12-09); moved onto goat2 `d94187eb1d` before delivery (no engine-claude
  change in between). Observed with `wc -l`: the next largest files in the crate are `process.rs` (1,323) and
  `engine/*`; `goat2-engine-acp` was not needed.
- Observed: `scripts/lib/mcp-catalog-codegen.ts` reads the generated `GOAT_READ_ONLY_TARGETS` block from
  `items.rs` by path, so that block and the GOAT MCP helpers stay in `items.rs`.
- Observed: the probe tests' `run_output` cases call `install_fake_cli` from the main probe test module, so they
  become a child module (`probe::tests::run_output`).

## Decisions

- `items.rs` (now 920 lines) keeps classification, `tool_body`, GOAT MCP targets, stored output and result text.
  Moved: `items/patch.rs` (file-change patch synthesis, line counts, redaction; 769),
  `items/prompts.rs` (AskUserQuestion, TodoWrite, ExitPlanMode, approval presentation; 233), and the test
  modules `items/file_change_patch_tests.rs` and `items/goat_mcp_read_only_tests.rs` at their old module paths.
- `probe.rs` (now 849) keeps the probe flow (`probe_core`, workspace and control/usage probes, skills).
  Moved: `probe/child.rs` (bounded child runs, `ProbeChildGuard`, capped line reads; 227),
  `probe/version.rs` (`--version` parsing, manifest models; 194), `probe/auth_status.rs` (auth status parsing
  and env credential checks; 289), tests in `probe/tests.rs` and `probe/tests/run_output.rs`.
- Submodules start with `use super::*;`. Moved private items widen to `pub(super)` only where the parent or a
  test uses them; the parent re-exports public and crate items explicitly. `scrub_unified_patch_with` has no
  caller outside `patch` but keeps its `crate::items` path behind `#[allow(unused_imports)]`.
- The four bounded 20 ms poll sleeps in `probe/tests/run_output.rs` moved unchanged and get a
  `discipline-allow: test-fixed-sleep` line, since `check-discipline` reads them as added lines.
- `docs/PROVENANCE.md` names `probe/{auth_status,child}.rs` next to `probe.rs` for the Bedrock/Vertex/Foundry and
  `ProbeChildGuard` row (review P2).
- Review: Codex gpt-6.1-terra xhigh, round 1 on `e30a40b4b1`: PASS, no P0/P1; one P2 (PROVENANCE path), fixed.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_w3-2-engine-claude-split` | PART_HOT W3-2 lane | engine-claude items/probe split | see the lane report (2026-12-09) |

## Verification Proofs

Observed on the rebased commit: `cargo test -p goat2-engine-claude` (all binaries pass, 31 tests in the moved
modules run under the expected paths), `cargo clippy -p goat2-engine-claude --tests -- -D warnings`,
`cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`,
`python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD`. A stripped
line comparison against the baseline shows only module wiring, `pub(super)` prefixes, removed test wrappers and
one rustfmt rewrap.

NOT RUN: Windows and macOS builds, full CI (`scripts/ci-full.sh`), load or flake proofs (no test logic changed).

## Open Gaps

- `crates/goat2-engine-claude/src/process.rs` (1,323 lines) is the next file over 1,000 in this crate.
