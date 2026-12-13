# Preserve staging when selected files are locked

## Plan and audit

- Issue #5812. The packaged Windows x64 Nightly `20261213.1` (`868bcae59b7c`) cleared unrelated staged entries on two selective Commit & push attempts while NTFS denied access to the selected file. Both HEAD and the local bare origin retained their original commits.
- In `crates/goat2-host-forge/src/forge/git_actions/stacked/commit.rs`, resetting the real index preceded staging, so a failed add discarded unrelated staged blobs. The same sequence was present at base `e9184d304207`.

## Build

- Prepare a private copy of the existing index while holding Git's worktree index lock. Reset the whole worktree by path, so Git leaves `ORIG_HEAD` alone, then stage the selection and atomically install the index only on success. Keeping the index format and flags avoids a separate `write-tree` and round-trip through `read-tree`. The unselected-conflict path continues to stage and commit only the selected files.
- The Windows regression in `crates/goat2-host-forge/src/forge/git_actions/partial_commit_tests.rs` retains a staged blob that differs from the working copy, holds a real exclusive handle to the selected file, and verifies both refusal and retry.

## Check

- Git for Windows 2.47.1 passed the revised command sequence with exclusive NTFS handles in ordinary, split-index, unborn-HEAD, and `core.ignoreStat` fixtures. Retry committed only the selected file. A competing Git add and branch checkout were refused while the index lock was held.
- An offline sparse partial clone with a missing excluded blob committed the selected file and retained the excluded entry's skip-worktree flag.
- Git for Windows follows an index symlink when locking and committing changes. GOAT resolves the same link before acquiring the lock and publishing the index.
- With `GIT_LITERAL_PATHSPECS=1`, Git treats `:/` as a filename. The reset runs from the repository root with `.` to include every path under the root with or without literal pathspecs.
- The first Fast Windows Rust run failed on duplicate trait methods in `crates/goat2-host/tests/remote_thread_promotion.rs`. That file matches the base at `e9184d3042079844d7d9bf5a0bea47f781761fb3`.
- NOT RUN: focused Cargo tests and a patched desktop build. The local environment preflight reports missing build prerequisites.
