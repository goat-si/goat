# Worktree launch: folder problems are not "not a Git repository" (#4106)

## Goal

A worktree launch whose project folder cannot be read (path missing or volume unmounted, macOS
privacy refusal, I/O error, stalled volume) says so, with its own reason, and can be retried; only a
readable folder that git calls no repository is "not a Git repository".

## Baseline & Audit Evidence

- Baseline: origin/goat2 `6a58c05b5a` (2026-12-07). Checked first for an existing fix: preflight on
  the tip unchanged, no open PR naming #4106 (observed: `git show`, `gh pr list`).
- Reported in #4106: on a macOS host with the checkout on an external SSD, `thread.launch` with a
  worktree strategy answered `Project "goat2" (<path>) is not a Git repository ... cannot be
  retried`, while `git rev-parse` there exited 128 with `fatal: Unable to read current working
  directory: Interrupted system call`.
- Inferred from code at the baseline: `crates/goat2-host-worktree/src/worktree/preflight.rs`
  `check_worktree_base` turned every non-zero `rev-parse --show-toplevel` into
  `NotRepository { check_failed: None }`, which `prepare.rs` maps to `invalid_input`, not
  retryable. A missing folder surfaced as `Failed to spawn Git process: No such file or directory`.
  `remote_dispatch.rs` (`execute_remote_launch`) called an unreadable default folder "not a Git
  repository" too (`.git` existence check that reads an I/O error as false).
- GOAT v1 `apps/server/src/orchestration-v2/WorktreePreflight.ts` (dev) has the same two-way split
  (not a repository / check failed): nothing to lift for the folder classes.

## Decisions

- New `crates/goat2-host-worktree/src/worktree/folder_access.rs`: reads the folder through the
  existing bounded `fs_gate` probe (5 s, also feeds host_status `foldersNotResponding`) and
  classifies an `io::Error` (NotFound/NotADirectory and Windows not-ready drive codes: missing;
  PermissionDenied: permission; anything else, and a probe that timed out: I/O). It also classifies
  git's own errno text (POSIX strerror, glibc and macOS spellings); git runs with `LC_ALL=C` for the
  check.
- Preflight probes before git (a stalled folder never starts a git that would hang 30 s), then reads
  a failed git's stderr: a system error inside git's own working-folder messages (`Unable to read
  current working directory`, `cannot change to`, `failed to stat`) names the folder; the same
  error about another file (git's config) is a retryable failed check. A git that cannot start,
  stalls or times out reads the folder again and blames it only when that read fails. Anything else
  keeps the old v1 wording and classes.
- Contracts: `PreparationFailureReason` (open enum) gains `folder_missing`,
  `folder_permission_denied`, `folder_io_error`; all three retryable.
- The summary a remote launch's origin receives names the reason:
  `Workspace preparation failed (folder_io_error): ...` plus the Retry line.
- A worktree launch without cwd or projectId whose host default folder cannot be read answers that
  folder reason (retryable) instead of `target_required` "not a Git repository"; the three reasons
  are `fixable` in `failure_classes.rs`, so the same clientRequestId runs once the folder is back.
- Host text only: the web draws the host's preparation message as is and ignores the reason
  (`projectThread.ts` drops it), so no locale strings change.

## Proofs

- Red first: `cargo test -p goat2-host-worktree --lib folder_access` failed 5 of 7 before the
  preflight change (the EINTR case answered `... is not a Git repository.`); the two
  `remote_dispatch` unit tests failed before their change. All green after.
- Review round 1 (gpt-6.1-terra xhigh, local, on `fe96170f01`): APPROVE, no P0/P1, four P2s fixed
  before the PR (narrow git matching, re-read on git errors, retryable default-folder reason,
  spawn-race re-read). Their three new worktree tests failed with the fixes taken out and the
  `failure_classes` test failed before its entries.

## Open

- Placement scoring (#4106 point 2) does not yet down-rank a host whose project folders do not
  answer; a probe that timed out does show in host_status `foldersNotResponding`.
- `part5_ops` (worktree handoff) still checks `rev-parse` with its own "Thread workspace is not a
  git repository" refusal before preparation; preparation itself now reports folder problems.
