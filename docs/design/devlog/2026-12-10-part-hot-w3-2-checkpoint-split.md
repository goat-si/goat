# PART_HOT W3-2: goat2-host-checkpoint `checkpoint/mod.rs` under 1,000 lines

## Goal

`crates/goat2-host-checkpoint/src/checkpoint/mod.rs` drops under 1,000 lines with zero behavior change, no public
path change and unchanged test names. It was the only production file over 1,000 lines in the crate
(`checkpoint/tests.rs`, 3,806 lines, is a test file).

## Baseline & Audit Evidence

- Baseline `origin/goat2` `1872e30532` (2026-12-10). Observed: `mod.rs` 3,433 lines, of which one
  `impl CheckpointService` block was 2,530 (lines 482-3011); next largest production file `capture.rs` 936.
- Observed: the module's 17 `tracing::` calls all sit inside that impl block and used the default target
  (`goat2_host_checkpoint::checkpoint`).

## Decisions

- The impl block moves, in its original method order and at the same indentation, into private sibling modules,
  each its own `impl CheckpointService` block: `lifecycle.rs` (construction, host wiring, shutdown, test pause
  points, locks), `index_store.rs` (index, revert markers, gated writes), `before_run.rs`, `after_run.rs`,
  `lists.rs` (`vcs_diff` lists plus the scope list helpers), `patches.rs` (patches, file contents,
  `serve_patch_in_cwd`, `serve_diff_file_contents_in_cwd`) and `restore_ops.rs` (restore and undo).
- `mod.rs` keeps the docs, declarations, constants, index types, the service struct, guards and the trailing
  helpers. It re-exports the two public `serve_*` functions at their old path and imports `turn_files` and
  `turn_files_with_filter` for their callers in other files.
- Each new file uses `use super::*;`. Formerly private methods and helpers become `pub(super)`, which reaches exactly
  the `checkpoint` module and its descendants, as private did before. Public methods are unchanged.
- Every moved log call carries `target: "goat2_host_checkpoint::checkpoint"`, so `GOAT2_LOG` filters match as before.
- `scripts/ratchets.json` is left untouched so concurrent W3-2 branches do not conflict.
- Result: `mod.rs` 637, `lifecycle.rs` 396, `index_store.rs` 292, `before_run.rs` 373, `after_run.rs` 413,
  `lists.rs` 642, `patches.rs` 369, `restore_ops.rs` 383 lines.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_part_hot_w3_2_checkpoint` | PART_HOT W3-2 lane | the split above | code `3e9f0e691e2` (2026-12-10) |

## Verification Proofs

On the code tip `3e9f0e691e2` (the split in `a76c0f0d6f0` plus a comment-only commit that gives the six moved
`#[allow(clippy::too_many_arguments)]` attributes their discipline reason), observed:

- Rebuilding the original `mod.rs` from the pieces, after removing only the added `pub(super) ` and tracing targets,
  differs from the baseline only in the new `mod`/`use` lines and six rustfmt rewraps of signatures that grew past
  the line width.
- `cargo test -p goat2-host-checkpoint --locked`: 103 passed, 0 failed (the crate declares 103 tests).
- `cargo clippy -p goat2-host-checkpoint --tests --locked -- -D warnings`: clean.
- `cargo check --workspace --all-targets --locked`, `cargo fmt --all --check`, `pnpm check:ratchets`,
  `python3 scripts/v1-lift.py --check`, `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings): all pass.
- C-Gate review (Codex `gpt-6.1-terra`, xhigh) of `a76c0f0d6f0`, with its own reconstruction: PASS, no P0-P3
  findings.

NOT RUN: Windows and macOS builds (Linux build host; the change has no platform-gated code).

## Open Gaps

- `rust-file-lines-over-1000` can drop by one once this lands; the ratchet edit is left to the coordinator.
