# PART_HOT W3-2: goat2-host-worktree structural split

## Goal

Cut every production Rust file over 1,000 lines in `crates/goat2-host-worktree/src` into topic modules with zero
behavior change: `worktree/setup_script.rs` (2,350 lines), `worktree/create.rs` (1,797), `worktree/prepare.rs`
(1,395) and `worktree/redact.rs` (1,268). Public and `pub(crate)`/`pub(super)` paths, tracing targets and test
names stay the same. `scripts/ratchets.json` is left untouched so concurrent W3-2 PRs do not conflict.

## Baseline

goat2 `5bf0eea627`. No other file in the crate's `src` is a production file over 1,000 lines (`worktree/tests.rs`
is test code and excluded by the ratchet).

## Result (lines)

| parent | lines | children |
|---|---|---|
| `worktree/setup_script.rs` | 2,350 -> 403 | `approval.rs` 571, `approval_store.rs` 428, `digest.rs` 526, `run.rs` 452 |
| `worktree/create.rs` | 1,797 -> 896 | `branch.rs` 566, `hooks.rs` 185, `submodules.rs` 177 |
| `worktree/prepare.rs` | 1,395 -> 429 | `flow.rs` 546, `setup.rs` 367, `deferred_setup_tests.rs` 72 (test) |
| `worktree/redact.rs` | 1,268 -> 670 | `log_line.rs` 319, `shared_ruleset_tests.rs` 287 (test) |

`rust-file-lines-over-1000` drops by 4 for this crate; the ceiling in `scripts/ratchets.json` is not changed here.

## Decisions

The method of the earlier W3 slices (`2026-12-08-part-hot-w3-s12-memory.md`):

- Cuts fall on whole top-level items with their docs and attributes, in their original order. Children sit in a
  folder next to the parent, start with `//!` topic docs and `use super::*;`, and the parent declares them after its
  imports and re-exports them with `pub use x::*;` (`use flow::*;` for `prepare/flow.rs`, which has no `pub`
  items). Every `goat2_host_worktree::worktree::{setup_script,create,prepare,redact}::*` path still resolves.
- Moved private top-level items become `pub(super)` (setup_script 24, create 12, prepare 5, redact 20). Moved
  `super::x` paths become `crate::worktree::x`.
- `ApprovedScriptDigests` (struct only) stays in `setup_script.rs`: `approval.rs` reads its private fields, and its
  `impl` lives in `approval_store.rs`. `select_project_setup` (`pub(super)`) stays in the parent.
- The six moved `tracing::warn!` calls carry `target: "goat2_host_worktree::worktree::<parent>"`, the target they had,
  so `GOAT2_LOG` filtering is unchanged. Their module path, file and line metadata follow the new files.
- Windows: the Unix-only imports of the setup runner (`Instant`, `GroupGuard`, `LineSplitter`, `AsyncReadExt`,
  `tokio::process::Command`) moved from `setup_script.rs` into `setup_script/run.rs` with their `#[cfg(unix)]` gates;
  `run.rs`'s `use super::*;` is also used by its off-Unix fallbacks. Inline test modules moved whole to
  `prepare/deferred_setup_tests.rs` and `redact/shared_ruleset_tests.rs` with their gates (`#[cfg(all(test, unix))]`,
  `#[cfg(test)]`) kept on the `mod` line, so module paths and test names are unchanged.

## Verification

See the PR body for the commands run on the final head.

NOT RUN: `cargo clippy --tests --target x86_64-pc-windows-msvc -- -D warnings` (the Windows target is not installed on
the lane machine; the cfg gates were checked by reading, and by the review).
