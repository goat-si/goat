# P5-09 build-slot waiting UI and worktree build-output cleanup

## Goal
Close what is left of the Part 5 item `P5-09` after #4925 (`.dSYM` preflight guard) and #4685/#4906
(`heavySlots` measurement and queue-aware placement): show a run that waits for a run slot, warn about
`.dSYM` bloat in a worktree, and offer a build-output cleanup on the worktree rows in Storage.

## Audit (base `origin/goat2` `417cba51f6a`)
- Build-slot waiting: the host already publishes `admission.waitingThreadIds` (`crates/goat2-host-core/src/core/sched.rs`
  `admission()`: threads held while the host is hard-held, or while it is critical and a run is starting, which
  hands out one run slot at a time). `apps/web/src/threads/PressureHoldBanner.tsx` showed only the measured hard hold
  with memory/disk/thermal reasons, so a thread waiting for the one slot a busy host gives out showed nothing.
  `heavySlots` reaches the fleet contract but no web surface needs it for this item.
- `.dSYM` and worktree cleanup: `scripts/disk-preflight.sh` warns about `.dSYM` bundles in the lane's own
  `target/` (#4925). Nothing reported build output per worktree, and the Storage worktree table
  (`apps/web/src/v1/seam/goat2/WorktreeTableSection.tsx`) could only remove whole worktrees.
- Simulator cleanup on exit: no product surface starts simulators for a worktree; the AGENTS.md section 8 rule
  covers lanes. Not applicable to this slice.
- `docs/backlog/P5.md` has no `P5-09` row (the Part 5 ids live in commit subjects and devlogs), so the receipts
  are recorded here.

## Changes
- Web: `PressureHoldBanner` shows "Waiting for a run slot on {machine}" with "Queued runs: N" for a thread listed in
  `waitingThreadIds` without a measured hard hold. It shows no place in line, because the scheduler picks by priority
  and waiting time. A hard hold without a memory, disk or thermal reason stays quiet as before. 9 locales.
- Contract (public wire, additive): `WorktreeInventoryRow.buildArtifacts` (optional; `folders`, `bytes` or null,
  `dsymCount`), client frame `clean_worktree_build_artifacts {path}` (keyed) and
  `CommandValue.worktreeBuildArtifactsCleanup {removed, bytesFreed, notes}`. Older hosts leave the field out and
  the UI then hides the action; older clients ignore the field.
- Host: `crates/goat2-host-worktree/src/worktree/build_artifacts.rs`. Build output is the top-level `target/` and
  `node_modules/` plus goat.json `buildOutputs`, each only while it is a real folder (no link), `git check-ignore`
  ignores it and `git ls-files` lists nothing tracked inside. The inventory measures folders, bytes and `.dSYM`
  count within one 1 s budget (rows not reached leave the field out). `clean` refuses a folder that is not a
  worktree of a registered project, the main checkout, a folder holding a project and a busy thread. It then takes
  the worktree's exclusive workspace lease (as GOAT 1 `WorktreeInventoryService.ts` does before a removal), checks
  for live terminals under the lease, and before each folder goes it checks again that no `.git` lies inside and
  that every path component is still a real folder inside the worktree. The lease moves into the blocking removal.
  A caller that goes away caches a non-retryable unknown outcome, so a same-key retry never removes again.
  Host-core wiring is ~50 lines (`core/commands/execute_2_3.rs`, `core/commands.rs`, `worktree/inventory.rs`);
  phones are refused (`crates/goat2-host-ws/src/ws/phone.rs`), like storage cleanup.
- Web Storage: each worktree row shows "Build output {size} · target/, node_modules/". A warning badge appears past
  50 `.dSYM` bundles, with a line naming the cause. "Clean build output" opens a confirmation listing the folders
  and path, and the result says what was freed and what was kept and why, or shows the refusal.

## Verification
- RED first: the banner tests failed before the banner change (2 failed of 3). With the lease and nested-repository
  checks switched off, `clean_runs_under_the_worktree_lease` and `clean_keeps_a_folder_with_a_nested_repository`
  failed.
- `cargo test -p goat2-host-worktree --lib build_artifacts`: 7 passed. `cargo test -p goat2-host --test worktree_threads`
  (the new `clean_worktree_build_artifacts_removes_ignored_build_output` plus the list/remove tests): 6 passed.
  `cargo test -p goat2-contracts`: all suites pass (codegen blessed, new fixtures).
- Web: PressureHoldBanner, worktreeInventory and host inventory unit tests pass, plus the
  `WorktreeTableSection.browser.test.tsx` browser test (light and dark): 5 passed. The `@goat2/client` suite passes
  (93 files).
- `pnpm -r typecheck`, `pnpm check:ratchets` (react-effect-hooks 141/141, manual-memo-hooks 37/37,
  v1-seam-pkg-v1-imports 201/201, rust-file-lines-over-1000 136/136, host-core-src-lines under 152090),
  `pnpm check:i18n` (0 problems), `cargo fmt --all --check`, clippy `-D warnings` on the touched crates
  (goat2-host-core `--lib`), `scripts/v1-lift.py --check` and `node scripts/check-discipline.ts origin/goat2 HEAD`
  (0 findings).
- Review: codex `gpt-6.1-terra` xhigh. R1 CHANGES with 4 P1s (lease/TOCTOU, nested repositories, cancellation
  replay, path components) and 2 P2s (queue order, inventory latency); all fixed with tests. R2 CHANGES with 1 P1
  (a cancellation was not cached) fixed in host-core with `cancelled_build_output_clean_answers_unknown_and_never_reruns`.
  That was the last round allowed.
- Fix forward (P2): a path component swapped for a link between the last check and `remove_dir_all` by another
  local process of the same user is still possible. Closing it needs handle-relative no-follow removal per platform.
- NOT RUN: `cargo clippy -p goat2-host-core --all-targets`. It fails on `origin/goat2` in the untouched
  `core/commands/computer_use_install_tests.rs` (unused imports, dead code).
- NOT RUN: Windows and Linux runs of the build-output tests (macOS only); the packaged Dev app.
