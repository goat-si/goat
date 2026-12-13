# Preserve staging when selected files are locked

## Plan and audit

- Issue #5812. The packaged Windows x64 Nightly `20261213.1` (`868bcae59b7c`) cleared unrelated staged entries on two selective Commit & push attempts while NTFS denied access to the selected file. Both HEAD and the local bare origin retained their original commits.
- In `crates/goat2-host-forge/src/forge/git_actions/stacked/commit.rs`, resetting the real index preceded staging, so a failed add discarded unrelated staged blobs. The same sequence was present at base `e9184d304207`.

## Build

- Use a private index for preparation, adapting the `read-tree` staging used for GOAT 1 commit context. Publish the resulting tree through Git's index lock only after staging succeeds. Leave the existing unselected-conflict path in place.
- The Windows regression in `crates/goat2-host-forge/src/forge/git_actions/partial_commit_tests.rs` retains a staged blob that differs from the working copy, holds a real exclusive handle to the selected file, and verifies both refusal and retry.

## Check

- Git for Windows 2.47.1 passed the revised command sequence while holding exclusive NTFS handles in ordinary, split-index, and unborn-HEAD repositories. Retry committed only the selected file in each setup.
- NOT RUN: focused Cargo tests and a patched desktop build. The local environment preflight reports missing build prerequisites.
