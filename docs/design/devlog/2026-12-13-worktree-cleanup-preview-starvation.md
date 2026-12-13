# Worktree Cleanup Preview Starvation Fix

## Goal
Stop automatic worktree cleanup preview from starving matured worktrees indefinitely whenever a new worktree enters the planned set during the 24-hour preview window (live repro: 108+ planned worktrees growing forever without deleting), while preserving the safety invariant that no unseen worktree is deleted before its preview window elapses or it is explicitly confirmed.

## Baseline & Audit Evidence
- Baseline commit: `0f756c0b65` on `origin/goat2` (2026-12-13).
- Observed in code (`crates/goat2-host-worktree/src/worktree/cleanup_core.rs:631-668` at `0f756c0b65`):
  - `gate()` checked `let covered = planned.iter().all(|p| state.planned.contains(p));`.
  - Whenever even 1 new worktree entered `planned` during the 24h wait (`!covered`), `gate()` overwrote `worktree-cleanup-preview.json` with `seen_at: None, confirmed: false`, resetting the 24h clock for every previously seen worktree.
  - `crates/goat2-host-core/src/worktree/cleanup_run/mod.rs:646-655` treated `preview.is_some()` as all-or-nothing, skipping every planned removal whenever any worktree was still in preview.
- Observed baseline ratchets (`pnpm run check:ratchets` at `0f756c0b65`):
  - `host-core-src-lines`: `110326 / 110330` (constraint: net production lines in `crates/goat2-host-core/src/` `<= 0`).
  - `rust-production-unwrap-expect`: `1943 / 1943` (zero new `.unwrap()` / `.expect(` in production Rust).
  - `rust-file-lines-over-1000`: `133 / 134` (`cleanup_core.rs` was 823 lines).

## Decisions
- Extracted the preview state machine into `crates/goat2-host-worktree/src/worktree/cleanup_preview.rs` (re-exported via `cleanup_core.rs`) to keep `cleanup_core.rs` well below 1000 lines and keep `crates/goat2-host-core/src/` net production lines strictly `<= 0`.
- Added per-path `PreviewEntry { started_at, seen_at, confirmed }` under `PreviewState.entries` (`#[serde(default, skip_serializing_if = "BTreeMap::is_empty")]`) with `normalized_entries()` backfilling legacy `worktree-cleanup-preview.json` files without losing existing `seenAt` or `confirmed`.
- Changed `gate()` to return `GateOutcome { preview, allowed }` with fail-closed `holds(&Path)`: matured (`checked_add(DAY_MS)` elapsed) or confirmed paths proceed to removal while unseen/immature paths stay in `preview`.
- Wired best-effort canonical/folded retirement (`retire_preview_async` / `retire_removed_worktree`) across automatic cleanup (`Removed`/`Retained`/`Unknown`), manual removal (`missing`/`Removed`/`Retained`/`Unknown`), and in-place worktree restore, plus `clear_preview_async` when worktree cleanup rules are disabled (`rules(&settings).is_none()`).
- Incorporated all Phase A audit findings (3 P1, 3 P2) and Dual C-Gate review findings (Reviewer A: 1 P1 canonical path matching in `retire_preview`, 3 P2, 2 P3; Reviewer B: 0 P0/P1, 1 P2, 2 P3).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat/fdda340b` | this thread | Per-worktree preview gating & starvation fix | pending commit (2026-12-13) |

## Verification Proofs
- RED (pre-fix, on `0f756c0b65`): `cargo test -p goat2-host-worktree batch_of_seen_worktrees_is_not_starved_when_new_worktree_joins` -> FAILED (`left: 6, right: 1`, reproducing starvation of 5 matured worktrees by 1 newly added worktree).
- GREEN (post-fix):
  - `cargo fmt --check` -> PASS (exit 0).
  - `cargo clippy -p goat2-host-worktree -p goat2-host-core --all-targets -- -D warnings` -> PASS (exit 0, 0 warnings).
  - `cargo test -p goat2-host-worktree --lib` -> PASS (`283 passed; 0 failed`, including 13 `cleanup_core` tests).
  - `cargo test -p goat2-host-core --lib matured_worktrees_clean_up_while_newly_added_worktree_waits_in_preview` -> PASS (`1 passed; 0 failed`).
  - `cargo test -p goat2-host --test worktree_threads storage_cleanup` -> PASS (`2 passed; 0 failed`).
  - `pnpm run check:ratchets` -> PASS (`host-core-src-lines: 110309 / 110330`, `-17` net production lines in `crates/goat2-host-core/src/`; `rust-production-unwrap-expect: 1943 / 1943`; `rust-file-lines-over-1000: 133 / 134`).
  - Dual C-Gate reviews (`antigravity / gemini-4-neon`, `full-access`): Reviewer A Round 2 PASS (`0 P0/P1`), Reviewer B PASS (`0 P0/P1`).
- NOT RUN: full workspace `cargo test --workspace`, Playwright web E2E, mobile simulator E2E (no web/mobile/contract files changed; Fast CI will run on PR head).

## Open Gaps
- Merge freeze active: PR will be opened Ready against `goat2` with 0 `ci:*` labels and `merge=false`.
