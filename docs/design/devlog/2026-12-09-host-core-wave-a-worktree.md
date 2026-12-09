# host-core Wave A: worktree domain out of goat2-host-core

## Goal
Cut `host-core-src-lines` by moving the host-free half of `crates/goat2-host-core/src/worktree/` into
`crates/goat2-host-worktree` and split every file over 1000 lines there. The goat2 ceiling sat at 170,313
with 170,311 measured, so unrelated PRs (#4795, #4797, #4810) failed on 10 to 90 added lines. No behavior change.

## Baseline & Audit Evidence
- Baseline `fff2ea78904` (observed, `pnpm check:ratchets`): host-core-src-lines 170311 / 170313,
  rust-file-lines-over-1000 230 / 230, host-core-internal-deps 36 / 36, crate-layer-violations 0 / 0.
- Observed at the baseline: `worktree/restore.rs` 3482 lines, `cleanup_run.rs` 2317, `remove_host.rs` 1177,
  `inventory.rs` 1107, all glue modules in host-core because parts of them read `crate::core::Host`.
- Inferred from reading code: most of each glue file never touches the host (snapshot apply and verify,
  restore marker, trash recovery, recreate; cleanup rules, git checks, preview file, report; inventory scan;
  removal receipts and branch checks), and `managed_record.rs` / `handoff_receipt.rs` touch it not at all
  (managed_record only borrowed host-core's Windows file-id helper).

## Decisions
- Host-free halves move to goat2-host-worktree as `restore_core/` (10 files), `cleanup_core.rs`
  (+ `cleanup_core_tests.rs`), `inventory_core.rs`, `remove_core.rs`; `managed_record.rs` and
  `handoff_receipt.rs` move whole. Each host-core glue module re-exports its core half, so every existing
  `crate::worktree::<glue>::...` and `goat2_host::worktree::...` path still resolves.
- The glue left in host-core is split under 1000 lines: `restore/{mod,in_place,fresh}.rs`,
  `cleanup_run/{mod,plan}.rs`. `plan_facts` stays in host-core (it reads cards, runtime, pressure and
  merged pull requests from the host).
- Moved items became `pub` (crate-private before); the crate is `publish = false`.
- Test hooks host-core tests read across the crate line (`inventory_core::STATUS_PROBES`, `git::spawn_log`)
  are `cfg(any(test, feature = "test-support"))`; `test-support` is only enabled from dev-dependencies.
- `managed_record.rs` carries a private copy of the Windows-only `windows_file_id`
  (from `goat2-host-core` `mcp/artifact_transfer.rs`) because goat2-host-worktree sits below host-core;
  `artifact_transfer.rs` is out of Wave A's scope and unchanged.
- goat2-host-worktree gains `futures-util` (already a workspace dependency); host-core's
  `[dependencies]` are unchanged.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_host-core-wave-a-worktree` | Wave A lane | worktree split | see PR (2026-12-09) |

## Verification Proofs
On the branch head before this entry (observed):
- `cargo check --workspace --all-targets` -> exit 0.
- `cargo clippy -p goat2-host-worktree -p goat2-host-core --all-targets -- -D warnings` -> exit 0.
- `cargo test -p goat2-host-worktree -p goat2-host-core worktree` -> goat2-host-worktree 202 passed,
  goat2-host-core 81 (80 passed, 1 ignored), 0 failed.
- `cargo fmt --all --check` -> exit 0; `node scripts/check-discipline.ts fff2ea78904 HEAD` -> 0 findings.
- `pnpm check:ratchets` -> exit 0: host-core-src-lines 165983 / 165983 (-4328), rust-file-lines-over-1000
  226 / 226 (-4), host-core-internal-deps 36 / 36, crate-layer-violations 0 / 0.
- A-Gate (independent read-only review, codex `xai/grok-4.7` xhigh): every moved item compared against
  `fff2ea78904`, only visibility, path and wrapping deltas; no P0/P1/P2.

- C-Gate (codex `xai/grok-4.7` xhigh, fresh runs on `ad53abb7ce`): fmt, workspace check, clippy, worktree tests,
  ratchets, discipline all PASS; `scripts/v1-lift.py --check` against a GOAT 1 checkout at `916b5ccc1b2` ->
  1571 lifted, 0 problems.
- After merging `origin/goat2` (with Wave B, #4826): host-core-src-lines 161003 (Wave B's 165331 minus this
  change's 4328), rust-file-lines-over-1000 223 (227 minus 4), host-core-internal-deps 35 / 35; locked at those.
- After merging `origin/goat2` again (Wave C #4829 and the `.4` batch): host-core-src-lines 159283,
  rust-file-lines-over-1000 220, locked; every other upstream ceiling kept. `file-lines-over-1000` (TS/JS)
  reads 6 / 4 on the merged tree from upstream files only (`apps/desktop`, `apps/web`; this branch changes none).
NOT RUN: Windows build of `managed_record.rs` (`windows_file_id` copy); no Windows target on this machine.

## Open Gaps
- P3: `mcp/artifact_transfer.rs` could import `windows_file_id` from goat2-host-worktree to drop the copy
  (outside Wave A's file scope).
- P3: `plan_facts` (about 250 lines) could move behind a small host port if host-core needs more room.
