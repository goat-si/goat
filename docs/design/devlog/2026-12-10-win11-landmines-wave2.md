# Win11 25H2 landmine audit, wave 2

## Goal
Decide the remaining `unknown` rows of `docs/design/windows-landmine-audit.md` that PR #4877 does not cover (process trees and held folders, long paths, script shims, Korean output, file locks and atomic renames) by live runs on Windows 11 25H2, and fix the real Windows bugs red-first.

## Baseline & Audit Evidence
Baseline `origin/goat2` `e02c13d8e7`. Windows 11 25H2 build 26200.7705, ko-KR, `LongPathsEnabled=0`, rustc 1.95.0. Probes ran in a scratch folder outside every GOAT data dir.

- Measured: rename over a file held with read+write sharing and no delete sharing fails with os error 5, old content kept, retry after release succeeds.
- Measured: delete of such a file fails with os error 32; with delete sharing it succeeds and the name is free at once.
- Measured: folder rename fails with os error 32 while a process (an orphaned grandchild included) has its cwd inside, and with os error 5 while any file inside is open.
- Measured: Rust std and Node 22 handle 309-316-unit Korean paths; git needs `core.longpaths=true` for deep files; a cwd beyond 247 units fails every spawn (os error 267).
- Measured: a 33,000-unit argv fails with os error 206 before launch.
- Measured: Windows PowerShell 5.1 on ko-KR emits CP949 without the `host_prepare_windows` prologue and UTF-8 with it.
- Read: setup scripts are refused off Unix (`setup_script.rs` `run_setup_script_with_options`).

## Decisions
- Reuse the existing v1-parity retry (`goat2_host_secrets::store::replace_file`, now public) for bot waits and the phone store, and `lock_retry::retry_io` inside `goat2-host-service`; a shared helper for the other replace-by-rename writers is fix forward.
- `segment::list` skips a leftover `.partial` it cannot delete on Windows (os error 5/32/33): it is excluded from the listing either way.
- Worktree removal already fails closed while a folder is held; a test now pins that on Windows.
- Two Windows-only test faults found on the way: `handles::tests` feeds POSIX lsof paths (now `cfg(unix)`); `dedupe_tests` asserted that no log line at all appears, and the host's AppContainer probe logs into that window now and then (it now asserts that the warning is absent).

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_win11-landmines-wave2` | Win11 landmines wave 2 thread | this wave | see PR |

## Verification
On Win11 25H2 at the branch head:
- Red first: the four new `#[cfg(windows)]` lock tests fail before the fix (os error 5 for the three renames, os error 32 for the partial) and pass after.
- `cargo test`: `goat2-thread-store`, `goat2-host-secrets`, `goat2-host-service`, `goat2-host-worktree` and `goat2-host-mesh` all pass. `goat2-host-core` lib: 6 failures that fail the same way at the base on this machine (`perf_p0_09_opted_in_stdio_server...`, `workspace_record_scan_has_one_overall_deadline`, `thread_turn_diff_reads_checkpoints...`, `cards_carry_their_folders_repository_key...`, `skips_base64_blob_storage...`, `linked_worktrees_of_one_repository_are_scanned_once`), plus `ticker_loop_backs_off...`, which failed once under the full parallel run and passes in isolation on base and branch.
- `cargo clippy -D warnings --all-targets` on the six touched crates: clean. `cargo fmt --check`, `cargo check --workspace --all-targets` (exit 0), `pnpm check:ratchets` and `node scripts/check-discipline.ts origin/goat2 HEAD` (0 findings; Node 22.14 needs `--experimental-strip-types`): pass.
- The worktree removal test: 50 runs, 50 passed (normal load, not under busy loops); it reaps cmd and its grandchild on every path.
- C-Gate (codex, xai/grok-4.7, xhigh, read-only): no P0/P1. Fixed before the PR: test reaping, the bot waits temporary on a failed rename, audit wording. Fix forward (P2/P3): retry off async workers, v1's stop-on-changed-destination, a warning for a held partial.

NOT RUN: real sshd end to end for the Korean output row; packaged desktop app with a data dir beyond 260 units; opencode2 runtime stop; worktree restore and device toolchain unlink sites; the worktree test's 50 runs under CPU load (busy loops on every core).
