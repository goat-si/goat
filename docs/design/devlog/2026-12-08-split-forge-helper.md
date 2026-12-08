# Split goat2-host-forge forge/helper.rs into topic modules (R17-SPLIT-FORGE-HELPER)

## Goal
Split `crates/goat2-host-forge/src/forge/helper.rs` (4724 lines, the longest remaining production Rust file) into
cohesive submodules under `crates/goat2-host-forge/src/forge/helper/` with zero behavior change, so every
resulting production file is under 1000 lines.

## Baseline & Audit Evidence
- Baseline `origin/goat2` `c31eb00a89` (observed): `helper.rs` 4724 lines, about 2611 production lines plus two
  inline test modules (`tests`, about 947 lines; `credential_writer_tests`, about 1165 lines).
- Observed: `cargo test -p goat2-host-forge -- --list` lists 447 tests (46 under `forge::helper::`).
- Observed: `node scripts/check-ratchets.ts` reports `rust-file-lines-over-1000` at 244 / 244 on the baseline.
- Observed: `scripts/lib/spawn-guard-allowlist.ts` keys `forge/helper.rs` for the `self.spawn()` name match in
  `Inner::spawn`. No other script reads the file by path; design docs and the backlog cite old line numbers as
  history.

## Decisions
- Lines moved verbatim by original line range; doc comments and attributes travel with their item. Layout:
  `helper.rs` (module docs, configuration and state types, `PauseMechanism`, `ALLOWED_ENV_VARS`,
  `validate_summary`, imports of sibling functions), `backend.rs` (`GitLabCliCredentialSource`, `HelperBackend`
  inherent methods, `Drop for Inner`, `ForgeBackend`), `scoped.rs` (`ScopedForgeBackend`), `process.rs`
  (`impl Inner`, spawn, priority lowering, initialization, child exit), `generation.rs` (`impl Generation`,
  `CallGuard`, `encode`), `wire.rs` (writer/reader tasks, quota, refusal and snapshot bookkeeping),
  `receive.rs` (`receive_frame`). Tests move to `helper/tests.rs` and `helper/credential_writer_tests.rs` under
  the same module paths, so test names are unchanged.
- Each submodule uses `use super::*;`. Items now reached across sibling modules are `pub(super)` (reach:
  `helper` and its descendants, the old file boundary). `super::X` paths in moved code became `crate::forge::X`.
  `GitLabCliCredentialSource` stays at `forge::helper::GitLabCliCredentialSource` through `pub use`.
- The spawn-guard allowlist key moves to `helper/process.rs` with `Inner::spawn`. `scripts/ratchets.json` is
  left alone because parallel split lanes land at the same time.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_r17_split_forge_helper` | r17 split-forge-helper lane | helper.rs module split | see origin report (2026-12-08) |

## Verification Proofs
Observed on Linux x86_64 (lidge) at code head `507c5e6f49`:
- `cargo fmt --check` -> exit 0.
- `cargo clippy -p goat2-host-forge -p goat2-host --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-forge -- --list` -> 447 tests, a sorted diff against the baseline list is empty.
- `cargo test -p goat2-host-forge` -> 442 passed, 5 failed. The 5 failures are
  `forge::git_actions::text_action_tests::{differently_named_fork_preserves_pinned_head,
  fork_parent_target_uses_fork_push_and_allows_same_named_branch, fork_push_keeps_the_validated_destination_when_config_changes,
  fork_push_keeps_the_validated_url_when_remote_config_changes, fork_parent_template_comes_from_parent_base_tree}`. They
  fail the same way (a local `git push` in the fixture exits non-zero) on the untouched baseline, so they are
  unrelated to this split. All 46 `forge::helper::` tests pass.
- `pnpm run check:ratchets` -> pass; `rust-file-lines-over-1000` 243 / 244 (down by one).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- Line multiset check: the stripped non-blank lines of the new files equal the original's, apart from rustfmt
  rewraps, `pub(super)`, the `super::` path rewrite and the new module docs and imports.
- NOT RUN: Windows and macOS builds (no cross target on this host); the moved `cfg(unix)` imports are gated
  the same way as the functions they import.
