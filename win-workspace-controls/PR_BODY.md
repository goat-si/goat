## Summary

On a Windows owner, Pen 2 workspace controls failed when they created a managed worktree. Examples are handoff to a worktree, restore, and changing a thread's workspace from another machine (`ui_thread_control.workspace/1`). The error was "Could not record the prepared checkout: managed worktree identity is unsupported on this platform". The cause was in `worktree/managed_record.rs`: it recorded a folder's identity only on Unix. The Windows post-merge run at `4424d4bb13` (DESKTOP-7ITA50E) therefore failed `remote_thread_view.rs` `workspace_controls_apply_and_replay_on_the_owner` 2/2.

- **Windows identity:** the folder is opened without following a reparse point (symlink or junction). Its identity is the volume serial number and file index from `GetFileInformationByHandle` plus its creation time. The helper is the one `artifact_transfer.rs` already uses, now `pub(crate)`. The git admin checks (`.git` gitfile, gitdir backlink) are shared by both platforms.
- **Removal re-checks the moved folder** (found in review, applies on every OS). Ownership is checked by path and then the folder is renamed to the trash, so a folder swapped in between would have been deleted. `RemovalInput` gains `moved_check`. Removal and Storage Cleanup pass it whenever a managed record matches. It compares the moved folder's device or volume, file number and birth time with the record (a rename keeps these). It runs after the rename and before git's entry is forgotten or anything is deleted.
- **Mismatched folders are kept:** on a mismatch the folder is renamed to `trash/worktrees/kept-not-goat-<id>`, a name without the move stamp, so the seven-day trash expiry never deletes it. The outcome is `Retained { Changed }`.

Removing a worktree from another machine stays Unix-only as before (`remove_host.rs` needs process groups).

## Verification

- **Windows (DESKTOP-7ITA50E, review worktree):** failing first at the merge base `a907571aac`. The test FAILED at `remote_thread_view.rs:1315` with "managed worktree identity is unsupported on this platform". At `8d61ef9767`: `workspace_controls_apply_and_replay_on_the_owner` 1 passed, `managed_record` 2 passed. The worktree removal and `remove_host` test modules are Unix-only, so NOT RUN there. Windows clippy stopped in a dependency on an existing lint (`crates/goat2-host-store/src/artifacts/blobs.rs:120`, unused `mut`), which this PR does not touch.
- **Linux at the rebased head:**
  - `cargo test -p goat2-host-worktree --lib`: 182 passed, including `a_moved_folder_that_fails_the_callers_identity_check_is_kept`.
  - `cargo test -p goat2-host-core --lib managed_record`: 2 passed, including `a_renamed_folder_is_still_the_recorded_one_and_a_new_folder_is_not`.
  - `cargo test -p goat2-host-core --lib worktree::`: passed. `cargo test -p goat2-host --test remote_thread_view`: 48 passed.
  - `cargo clippy -p goat2-host-core -p goat2-host-worktree --all-targets -- -D warnings`: clean.
- **Local Terra xhigh review, two rounds:**
  - Round 1, P1: the folder could be swapped before the move. Fixed by the moved-folder check.
  - Round 2, P1: a kept folder would still expire from the trash. Fixed with the unstamped name. That fix landed after round 2, as the last allowed round.

NOT RUN: macOS (the Unix path is unchanged apart from the new moved-folder check, which the Linux tests cover); the full workspace suite.
