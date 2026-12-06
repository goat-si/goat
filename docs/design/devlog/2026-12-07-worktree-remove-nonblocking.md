# 2026-12-07 worktree removal off the async runtime

Lane `goat2_worktree_remove_nonblocking`. Incident 2026-12-07 ~05:21-05:37 KST: one MCP `remove_worktree`
sat about 10 minutes in "Removing a worktree" and goat2-host stalled with it (2-5.5 s permit and event-loop
stalls on unrelated threads, busy disk). Base: origin/goat2 `448883b091f`.

## Cause

`crates/goat2-host-worktree/src/worktree/removal.rs` ran `std::fs::remove_dir_all` of the moved worktree, the
admin-entry removal (under the repository admin lock), the re-hash scratch folder and the rename directly on a
Tokio worker. `remove_host.rs` deleted the scratch folders and rewrote the managed record the same way. Only
the git commands had time limits.

## Change

- The rename, admin-entry removal, re-hash scratch folder, moved-folder deletion, scratch folders and
  `managed_record::retire` run on the blocking pool.
- The moved folder's deletion is waited for at most `DELETE_WAIT` (20 s). A slower one continues in the
  background and the outcome is `Removed { deleting_in_background: Some(path) }`, shown as a note. A folder
  left behind stays under `trash/worktrees`, which the cleanup run's trash expiry removes.
- After the checks pass, the rename and every later step run as one spawned task. The caller waits at most
  `FINISH_WAIT` (60 s) and otherwise gets `Unknown` saying the removal continues in the background. A
  cancelled caller no longer leaves a moved folder half handled. Deletion still happens only after the
  re-hash matches the snapshot.
- Same-repo `git status` pile-up: the inventory scans (`scan_one`/`unsaved_work`) run before the lease and
  again inside `still_free` and do not take the admin lock, so the pile-up was not shown to be lock-caused.
  Same-repo create/prune admin calls do wait on `admin.rs` `lock`. Not changed here.

## Proof

- RED at `c18f7fe0a48`: `blocked_deletion_does_not_stall_runtime_and_returns_background_marker`
  (current_thread runtime, injected deleter that blocks) failed with "ping stalled while deletion was blocked".
- GREEN after the fix, plus `a_stuck_step_after_the_move_still_answers_and_finishes_in_the_background` (holds the
  repository admin lock).
- `cargo fmt --check`; `cargo test -p goat2-host-worktree` (171 passed); `cargo test -p goat2-host-core worktree`
  (74 passed); `cargo clippy -p goat2-host-worktree -p goat2-host-core --all-targets -- -D warnings` clean;
  `cargo test -p goat2-host --test mcp_worktree --test worktree_threads` (all passed). macOS, juns-macbook-pro.
- NOT RUN: load or flake proof (owner's daily machine), Linux/Windows, host-level test of the retire bound.
