# P4-E2: status index copy (PERF-P1-07 worktree stat) and the two-scan cap (PERF-P0-06)

Lane P4-E2-APFS-Paging, macOS lane machine (Mac mini), base `origin/goat2` `f48419252fd`.

## Audit at base

- PERF-P1-05 (finished threads paged inside large launches): already DONE at base (#4853, web "+N more" adds 50
  per press in `launchGroupShowMore.ts`; host card frames carry child counts only; P4-E devlog). No new work.
- PERF-P0-06 (`git status` at most 2 at once): `24161459006` coalesces raw status per worktree (8 readers: 64 git
  children / 8 porcelain down to 15 / 1) and a static `READS` semaphore of 2 covers each scan
  (`crates/goat2-host-forge/src/forge/git_actions/status.rs`). No test covered the limit across different
  worktrees; every existing test used one repository.
- PERF-P1-07 second half (faster worktree stat): open. Every host git runs with `GIT_OPTIONAL_LOCKS=0`
  (`crates/goat2-host-worktree/src/worktree/git.rs`), so a status read never writes the stat data it refreshed
  back to the index, and a stale index is hashed again on every read.

## Measurement (before)

Scratch linked worktree of this repository (21,259 tracked files), APFS, git 2.53.0,
`GIT_OPTIONAL_LOCKS=0 git status --porcelain=2 --branch -z --untracked-files=normal`, 3 runs each:

| State | ms |
|---|---|
| right after `git worktree add` (racily clean entries) | 516, 355, 352 |
| every tracked file touched (stale stat, same content) | 1652, 1609, 1547 |
| after `git update-index -q --refresh` | 61, 57, 57 |

## Change

`crates/goat2-host-forge/src/forge/git_actions/restat_index.rs` (new) and `status.rs`:

- After a porcelain read through the real index that took at least 100 ms, a background task takes one of the two
  `READS` permits, copies the index into `$TMPDIR/goat2-status-index-<uid>` (created 0700; refused unless a real
  folder owned by this user with no group/other access), runs `git update-index -q --refresh` with
  `GIT_INDEX_FILE` naming the copy (exit 0 or 1; 1 is an entry that needs update or merge, the copy is still
  written), and installs it only if the real index still has the identity it copied (device, inode, size, mtime,
  ctime; git replaces the index by rename, so every write changes the inode).
- Porcelain and `diff-index` numstat read the copy while the real index identity matches. A read through a copy
  that git cannot answer forgets the copy and reruns on the real index. Any write to the real index (an agent's
  add, commit, checkout) retires the copy until the next slow read.
- The real index is never locked or written. A split index (`sharedindex.*` beside it) and a held
  `index.lock` skip the refresh. At most 32 copies; the oldest is removed. Unix only; elsewhere reads are unchanged.
- No contract, client or host-core change (`host-core-src-lines` 152078 / 152090).

## Measurement (after)

`GOAT2_RESTAT_BENCH_REPO=<worktree> cargo test -p goat2-host-forge --lib restat_index_bench -- --ignored --nocapture`,
the whole `read_git_status` (porcelain, remotes, default branch, numstat, ahead counts, provider), 8 reads 1.5 s
apart on the same 21,259-file worktree:

| State | first read (real index) | reads with the copy |
|---|---|---|
| every tracked file touched | 1733 ms (second read 1572 ms, refresh still running) | 99-109 ms |
| fresh `git worktree add` | 533 ms | 99-110 ms |

## Tests (red first)

`crates/goat2-host-forge/src/forge/git_actions/restat_index_tests.rs`:

- `status_scans_across_worktrees_stay_at_two`: six worktrees read at once, each porcelain held until release;
  at most 2 ran together and all 6 ran. Red with `READS` raised to 8 ("a third scan started").
- `stale_index_is_read_through_a_refreshed_copy_and_never_written`: same answer through the copy (modified,
  staged, untracked), real index bytes and mtime unchanged. Red with the copy lookup removed ("the second read
  did not use the copy").
- `a_changed_real_index_retires_the_copy`: a staged change after the refresh shows and reads the real index.
- `an_unreadable_copy_falls_back_to_the_real_index`: a corrupted copy, then the real index, same answer.
  Red with the copy lookup removed.

## Verification

- `cargo test --locked -p goat2-host-forge` (`RUST_TEST_THREADS=4`): 484 passed, 0 failed, 1 ignored (the bench).
- `cargo clippy --locked -p goat2-host-forge --all-targets -- -D warnings`: clean. `cargo fmt --check`: clean.
- `pnpm check:ratchets`: pass; `host-core-src-lines` 152078 / 152090, `rust-file-lines-over-1000` 136 / 136,
  `react-effect-hooks` 141 / 141.
- NOT RUN: Windows build of the non-Unix fallback (no Windows target on this machine).
