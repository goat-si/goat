# PART_HOT W4 B1c: host-core helpers move to host-mesh and host-worktree

## Goal
Five helper files that name neither `Host` nor `core` leave `crates/goat2-host-core/src` for existing crates
(docs/lanes/PART_HOT_W4.md §4.2), so their tests run under `cargo test -p goat2-host-mesh` and
`cargo test -p goat2-host-worktree` without compiling host-core. `crates/goat2-host-core/Cargo.toml` stays unchanged.

## Baseline & Audit Evidence
Baseline `origin/goat2` 49aa9a0210 (2026-12-08). Observed: `python3 docs/lanes/PART_HOT_W4_measure.py modules` reports
173,026 host-core prod lines in 330 files; `check-layers.py` reports 0 violations. Inferred from code: every caller uses
`crate::code_join`, `crate::identity`, `crate::tailnet` or `crate::git_text_history`. The only core-bound piece is the
`text_generation_route(providers, settings)` wrapper, which reads core's `Providers` and `SettingsStore`.

## Decisions
- `code_join.rs`, `identity.rs`, `tailnet.rs` and their `*_tests.rs` move to `crates/goat2-host-mesh/src` (layer 3)
  by git rename. Core re-exports them with `pub use goat2_host_mesh::{code_join, identity, tailnet}` in `lib.rs`.
- `git_text_history.rs` and `text_generation_route.rs` move to `crates/goat2-host-worktree/src` (layer 2).
  `git_text::selection_ready` and its test move into `text_generation_route.rs`. The core wrapper moves into
  `crates/goat2-host-core/src/git_text.rs`, and `thread_actions/title.rs` calls it there.
- Only items core calls are widened to `pub`. The read-only review (Grok 4.7) found no P0/P1. Its P3s are fixed:
  narrower visibility and three docs repointed.

## Commits
Branch `goat2_w4_b1c_mesh_worktree_moves`: 1a313e5a2a (move), ac0dd1089b (discipline allows on two bounded polls),
0661709620 (review P3s), plus this entry.

## Verification (observed on 0661709620)
`cargo fmt --check` 0; clippy for mesh, worktree, core and host with `--all-targets --locked -D warnings` 0;
mesh 183 passed / 1 ignored (needs a built goat2-pen); worktree 192 passed; core `--lib` 1,451 passed / 3 ignored;
`check-layers.py` 0 violations; `pnpm check:ratchets` 0; `check-discipline.ts origin/goat2 HEAD` 0 findings.
Host-core prod lines: 173,026 -> 171,665 (-1,361), files 330 -> 325.

NOT RUN: `cargo test -p goat2-host` integration tests, the macOS/Windows build, and full CI.
