# Worktree P5-07: on-merge cleanup, measured bytes, other GOAT homes, worktree.restore

## Goal
Finish the four open Part 5 `P5-07` worktree items on `origin/goat2`:

1. `worktree_on_merge`: a merged pull request reaches a clean, idle worktree under the cleanup rules, never a dirty, busy or other-home one.
2. Real `bytes`: report entries, `bytesFreed` and inventory `sizeBytes` carry measured sizes, null only when unmeasured.
3. `otherGoatHomes`: cleanup never removes a worktree another GOAT home on this machine binds.
4. `worktree.restore`: an MCP tool (`goat_describe` / `goat_call`) over the existing `RestoreThreadWorkspace` command, with authorization and `clientRequestId` replay.

## Baseline & Audit Evidence
Base `origin/goat2` `fb44541de7`. Observed in the source at that commit:

- `crates/goat2-host-core/src/worktree/cleanup_run.rs`: the header said `worktree_on_merge` "fails closed", there were no other-GOAT-home bindings, and `bytes` stayed null.
- The inventory set `size_bytes: None`.
- `docs/PROVENANCE.md` deferred v1 `otherGoatHomes.ts`.
- No MCP path wrapped `RestoreThreadWorkspace`.

The GOAT 1 references (origin/dev `905c3e48af9`) are `apps/server/src/otherGoatHomes.ts`, `storageCleanup.ts` (cleanWorktrees 600-760), `storageCleanupPullRequest.ts` and `storage/AuxiliarySqliteWorkerSource.ts` (the worktree-path query and its 100,000-row cap).

## Decisions
- **On merge.** `ForgeHost::merged_pr_for_worktree` (`crates/goat2-host-forge/src/forge/host/thread_links.rs`) accepts a linked pull request only when all of these hold:
  - it was found from inside that worktree;
  - its head is the worktree's branch;
  - it merged after the thread began (`is_historical_pr_for_thread`);
  - no link of the same repository and branch is still open.

  Step 2 of the plan keeps the worktree when HEAD was committed after `mergedAt`. GOAT 1 compares the pull request's head SHA here; links carry no SHA, so the commit time stands in for it. The existing commit-saved and local-change checks still run.

  `pr_sync.rs` `finish` wakes a cleanup pass (`request_sweep`) when a merged link is seen and the rule is on. Preview gating and the pre-move rechecks still apply.
- **Bytes.** `crates/goat2-host-worktree/src/worktree/disk_usage.rs` does a bounded walk:
  - It never follows a symlink and never enters a Windows reparse point.
  - It skips other devices and counts a hard link once.
  - On macOS it counts APFS private size, so clone-shared blocks are left out.
  - Any bound or unreadable folder gives null.

  Each cleanup entry is measured before removal (1M entries / 15 s), and `bytesFreed` sums the removed entries. The inventory shows remembered sizes and measures the rest within 1.5 s per call.
- **Other homes.** `crates/goat2-host-worktree/src/worktree/other_homes.rs` reads the homes beside the data dir:
  - GOAT 2 sibling data dirs (`.goat2`, `.goat2-*`): `worktrees/managed.json` and `threads/*/card.json` `workspace.worktreePath`.
  - GOAT 1 homes (`.goat`, `.goat/desktop`, `.goat/desktop-nightly`, `.t3`, `GOAT_HOME`): `statev2.sqlite`, read-only, capped at 100,000 rows.

  A home whose data exists but cannot be read keeps every worktree. The guard runs in plan step 1 and again in the pre-move recheck, as v1's `blockedSinceCheck` does. Because the base is the data dir's parent, a scratch test host only ever sees its own scratch siblings.
- **Restore.** `worktree.restore` lives in `catalog/part5_ops.json`. Its arguments are `goat2-host-ports` `WorktreeRestoreArgs`; the router validation is in `goat2-host-mcp` and the handler in `goat2-host-core/src/mcp/part5_ops.rs`. It requires full access and a target that is the caller's own thread, a child or a thread it launched; outside clients are refused. It runs `Command::RestoreThreadWorkspace` keyed by `mcp_command_key`. GOAT 1 had no such MCP tool; this is a GOAT 2 addition.
- **Ratchet.** `host-core-src-lines` had 21 lines of headroom, so new logic lives in `goat2-host-worktree` / `goat2-host-forge`. The pure folder-age and trash-expiry helpers moved verbatim from `cleanup_run.rs` to `goat2-host-worktree/src/worktree/cleanup_fs.rs`.

## Verification
Observed on the lane branch:

- **Failing first.** With the production files from `origin/goat2` and the new tests:
  - `worktree_on_merge_reaches_a_clean_idle_worktree_of_the_merged_branch` failed with keep "no rule applies";
  - `a_worktree_another_goat_home_records_is_kept` failed with remove "no thread uses it";
  - `a_removed_worktree_reports_its_measured_bytes` failed: no measured bytes;
  - `mcp_part5_ops` `worktree_restore_brings_back_a_snapshotted_child_worktree_and_replays` failed with `unknown_path`.

  All pass on the branch.
- `goat2-host-worktree` lib 201/201, including the new `disk_usage` and `other_homes` units: symlink loop, hard link, mount bound, sibling records, thread cards, unreadable data, GOAT 1 database.
- Host-core `worktree::` 92 passed, 1 ignored.
- `goat2-host` integration: `mcp_part5_ops` 10, `worktree_restore` 13, `worktree_threads` 34, `inbox_frames` 7, `pr_card_state` 7, `restore_setup_race` 1.
- `goat2-host-ports`, `goat2-host-mcp-catalog` and `goat2-host-mcp` lib pass.
- `cargo fmt --check` and `cargo clippy ... --all-targets --locked -D warnings` are clean.
- Review round 1: grok-4.7 returned CHANGES with one P1, the merge matcher ignoring checkout, repository and open links. Fixed red-first (the other-checkout and open-link cases in the test above). Its P2s were fixed in the same commit: the restore guide's key wording, Windows reparse points, the GOAT 1 row cap, and strict sibling listing.
- Review round 2 (`00dbb739f4`): APPROVE, no P0/P1. Its remaining P2s go to Open below.
- `pnpm check:ratchets` is green (`host-core-src-lines` 170309/170313, `prompt-budget` unchanged). `node scripts/check-discipline.ts origin/goat2 HEAD` reports 0 findings.
- `NOT RUN:` Windows and Linux runs of the new tests; load/flake proofs (no fake-child deadline tests were added).
- `NOT RUN:` the full `goat2-engine-acp` suite. Its antigravity sign-in timing test `code_login_rejects_huge_no_newline_stdout_boundedly` failed under load in code this change does not touch; only the `GOAT_MCP_TOOL_NAMES` list changed there.

## Open (fix forward, P2/P3)
- A custom `GOAT2_DATA_DIR` whose parent is not the user's home sees no `~/.goat2*` / `~/.goat` homes. Reading the real home from every scratch host would break test isolation; this needs an explicit home option.
- Link records carry no head SHA. Committer time after `mergedAt` stands in for GOAT 1's `headSha` equality.
- Hard links shared with files outside the tree count fully. The size cache is keyed by path string.
- Same-device bind mounts are walked on Unix. The GOAT 1 read has the 100,000-row cap but not v1's 8 MB cap.

## Follow-up: remaining gaps (branch `goat2_p507-worktree-4-gaps`)
Base `origin/goat2` `e02c13d8e7` (after #4707 and the Wave A move #4835).

### Audit
All four items above are on the base and wired end to end: the on-merge rule (`plan.rs`, `pr_sync.rs` wake), measured `bytes` (`disk_usage.rs`, report and inventory), other GOAT homes (`other_homes.rs`, plan and recheck), and `worktree.restore` (`catalog/part5_ops.json`, `goat2-host-mcp` router, `goat2-host-core/src/mcp/part5_ops.rs`, `mcp_part5_ops` tests). Two items of the Open list above were real gaps: automatic cleanup removed a worktree with a live terminal in it, and the recheck before a move did not match the merged pull request again.

### Changes
- **Open terminals.** `TerminalService::open_terminals` (`goat2-host-terminal`) lists the live terminals of the per-user core once per pass, this host's and every other owner's, without starting a stopped core (none running: none open; unread within 5 s: every worktree is kept). The plan (`plan.rs`, next to the other-homes check) and the recheck before each move keep a worktree a live terminal works in or below with "open terminal", as GOAT 1 does (`storageCleanup.ts` `hasTerminal` :537-547, :637, :760 @ `905c3e48af9`). The explicit remove path still closes this host's terminals first; automatic cleanup never closes one.
- **Merged PR recheck.** `Decision.merged_pr` carries the pull request a `worktree_on_merge` removal relies on. The recheck asks `ForgeHost::merged_pr_for_card` (also used by the plan) again and keeps the worktree with "pull request changed since check" when the match is gone (for example an open pull request of the same branch linked after the plan) or names another pull request.
- **Ratchet.** The report-entry builder moved from `cleanup_run/mod.rs` to `Decision::entry` in `goat2-host-worktree`; `host-core-src-lines` is 159062 against the base's 159070.

### Verification
- **Failing first** (production files from the base, new tests): `an_open_terminal_keeps_its_worktree_in_the_plan_and_before_the_move` failed with remove "no thread uses it"; `an_open_pull_request_linked_after_the_plan_keeps_a_merged_worktree` failed because the run removed the worktree. Both pass on the branch, with `open_terminals_names_live_folders_of_every_owner_without_starting_a_core` in `goat2-host-terminal`.
- **Gates** (codex `xai/grok-4.7`, xhigh). A-Gate: APPROVE, all four items wired, no P0/P1; its P3s (stale PROVENANCE path, stale inventory comment) are fixed. C-Gate: CHANGES with two P1s in `open_terminals`, both fixed: a `terminal.list` answer without its `terminals` array read as "none open" (now unknown, so every worktree is kept), and terminal folders were canonicalized on an async worker inside the timeout (now `spawn_blocking` under the bound, and the RPC uses `call_within`). Every state but `finished` now counts as open, as the core's own count does (GOAT 1 keeps `starting`). The unit test's `starting` case failed first on the earlier code; the malformed-list case was added to the same test and passes on the fix (its red run was not observed separately).
- Gate commands and results are listed in the lane report.

### Open (fix forward, P2/P3)
- GOAT 1 also keeps a worktree for a session whose recorded `worktreePath` is the worktree after its shell has `cd`'d out; GOAT 2 terminals carry only the core's `cwd`.
- The recheck matches the merged pull request by number. It does not compare a changed `mergedAt` with HEAD's commit time again; the HEAD check still stops a new commit.
- The recheck lists the core's terminals once per removal, and `list_worktrees` once per call (each bounded by 5 s).
- A worktree the recheck keeps is reported without the size measured for it.
