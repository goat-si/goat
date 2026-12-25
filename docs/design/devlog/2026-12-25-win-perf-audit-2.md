# Windows child-process leaks and test baseline, part 2

Follows [part 1](./2026-12-25-win-perf-audit.md) (#7317) and takes its open gaps 1 and 3.

## Goal

The callers that part 1 left open end everything they started when they time out or are cancelled, and every test that
fails on Windows is either fixed or has a named reason and owner.

Work class: C3 (shared process helper, several crates).

## Baseline & Audit Evidence

Baseline `68496886168c` (goat2 with #7317), 2026-12-25, native Windows 11, rustc 1.95.0.

`cargo test --no-fail-fast` for terminal, service, assets, sandbox, pen-net and cloud (all targets) and `--lib` for
engine-api, checkpoint, worktree, mesh, projects, ports, forge and engine-claude: **21 failed**, the same 21 as part 1.
Cloud (192) and engine-claude (167) pass.

### The three open callers

| # | Caller | What stays running |
|---|---|---|
| L1 | `goat2-host-cloud/src/drivers/codex/cli.rs` `run_keeping`, `codex/follow.rs` `start`, `grok/send.rs` `Talk` | `GroupGuard` does nothing on Windows and `kill_on_drop` ends one process, so what codex, claude, grok, gh or the real git started goes on. |
| L2 | `goat2-engine-claude/src/project_mcp.rs` `git_says_untracked` | Past 2 s it kills the wrapper on PATH. The real git goes on. |
| L3 | `goat2-host-service/src/service/opencodex_child_link/ocx.rs` | A stopped `ocx-child` leaves what it started. |

`claude/terminal.rs` is compiled on Unix only (`claude.rs:6`), so part 1's fourth cloud site has no Windows leak.

L3 cannot use the job of the others. `ocx-child attach` starts its daemon with `CREATE_BREAKAWAY_FROM_JOB`
(OpenCodex `native/ocx-child/src/platform.rs:1258`) and has no fallback, and a job without
`JOB_OBJECT_LIMIT_BREAKAWAY_OK` refuses that, so every attach would fail.

### The 21 failures

| Tests | Cause | Kind |
|---|---|---|
| `volume_guard` (3) | Fake paths such as `/Users` get the current drive on Windows. | test |
| `activation::update_refuses_a_locked_prefix_before_recovery` | The child runs without `TEMP`, so its temp folder is the Windows folder. | test |
| `browser_capture::stale_profile_cleanup`, `browser_install::stale_cleanup` | `File::open` cannot open a folder on Windows, so the test cannot age it. | test |
| `browser_capture::real_browser_capture`, `refuses_nonempty_profile`, `public_proxy::real_interface_addresses` | Page capture is refused on Windows by design (`browser_capture.rs:738`, `public_proxy.rs:181`). | test |
| `agent_files::workspace_save_*` (2) | Saving into a workspace is refused on Windows by design (`agent_workspace_save.rs:71`). | test |
| `checkpoint` `restore_isolation`, `restore_plan_tests` | A symlink needs a privilege. A junction does not. | test |
| `secret_intake::a_ledger_that_is_lost_while_the_host_runs` | Windows refuses to delete the open database, so this loss cannot happen there. | test |
| `command_receipts::a_new_folder_*`, `repo_map_policy::blocks_sensitive_*` | `/srv` and `/etc` are not absolute paths on Windows. | test |
| `sandbox::tests::managed_egress_proxy_*` | Its container target `/workspace` is checked as a path of this computer (`goat2-sandbox/src/container_mounts.rs:237`). | product, no owner yet |
| `goat2-sandbox` (4) | Two macOS profiles (test) and one container target as above. `scratch_folders_are_exact_write_paths`: `policy/paths.rs:55` calls a `\\?\C:\` path not absolute (likely product, not traced to a caller). | off limits here, no owner yet |

One product bug found while reading them: **V1** `volume_guard.rs` `mount_is_readonly` reads the read-only attribute of
the folder on Windows. Windows sets it on ordinary customised folders and ignores it for writes, so an update is refused
as "on a read-only volume", while a volume that really is read-only passes.

## Decisions

Plan, before any product change.

1. **No new job kind.** The first plan gave `ocx-child` a job that allows breakaway. The audit measured that under a host
   whose own job refuses it (Task Scheduler), the daemon then starts, but stays in the host's job and ends with it. Today
   that attach fails and is rolled back, which is better.
2. **L1.** `cli::spawn` answers the child and one `Group`, which holds the `GroupGuard` and the `ProcessTree`.
   `disarm` (the leader was waited for) also releases the tree, `kill_now` also closes it, and dropping it ends both.
   All four callers use it, so the two systems end and let go at the same places.
   A job ends its processes a moment after it closes, so `Scratch` tries its removal again on Windows, on a thread of its
   own and for at most 5 s. Otherwise a stopped start leaves its clone in the temp folder.
3. **L2.** `ProcessTree::spawn_std`. The tree closes on every way out, as part 1 decided for read-only git.
4. **L3.** `connect status` and `detach` start in a `ProcessTree`: neither starts the daemon. A timeout or a dropped call
   ends the tree, a normal exit releases it. Read from its source, `ocx-child` itself starts nothing in these two
   commands, so this covers a launcher of that name on PATH, whose real program would go on after GOAT gave the home lock
   back. If the host dies during a detach, the detach now ends too. Its record stays `detaching`, and the
   owner detaches again. **`attach` stays outside any job**, because it starts the daemon. A test holds that in place.
5. **V1.** Ask the volume (`GetVolumeInformationByHandleW`, `FILE_READ_ONLY_VOLUME`) on the folder, opened without any
   access right and with backup semantics. A file system that does not know the question passes, as today. Any other error
   refuses.
6. **Tests of the baseline.** No assertion is dropped where its behavior exists. Unix paths become paths of the system
   under test, links become junctions, folders are opened with backup semantics. Where Windows refuses by design, the
   success half runs on Unix and a Windows test asserts the refusal by its kind. `managed_egress_proxy_*` is split: the
   environment half runs everywhere, the container half stays red on Windows, because its cause is a product bug. The
   activation test's child gets only `TEMP` and `TMP`, never the real profile. The container half uses the normal temp
   folder, where it relied on a `/tmp` that Windows rarely has.
7. **Not touched:** `goat2-sandbox`, `goat2-engine-claude/src/launch`, `goat2-host-core/src`, `apps`, `scripts/ratchets.json`.

Tests first, each seen failing on the baseline. No deadline runs before the grandchild has proved that it runs: either
the wait is a separate step with its own limit, or the clock is paused and the test advances it itself once the grandchild
was seen alive. The real time taken is bounded well below the grandchild's minute.

| Test | Proves |
|---|---|
| cloud `cli::run` past its limit, and dropped | L1, and that the folder it ran in goes |
| cloud `follow::start` when its runtime ends (`shutdown_timeout`); `Talk` dropped | L1 |
| cloud `cli::run` after a normal exit | what was left running on purpose goes on |
| `project_mcp` past its limit | L2 |
| `ocx` status past its limit, detach dropped | L3 |
| `ocx` attach dropped, and an attach that starts a daemon | attach is in no job of GOAT's (both pass before and after) |
| `volume_guard` with a folder that has the read-only attribute | V1 |

Checks: the baseline commands again, compared by test name. The new process tests 50 times under load.
`cargo clippy --all-targets -- -D warnings` and `cargo fmt --check` on the changed crates, `pnpm check:ratchets`,
`scripts/check-layers.py`.

### Plan audit

Independent review by Claude Opus 5.6 (high), 2026-12-25. Round 1 had one blocker, the breakaway job (decision 1), and is
folded in above with its other findings: the clock, the folders left behind, the sandbox rows, the refusal kinds, the
volume query and the drop order of `Group`. Round 2: PASS.

One premise of that round did not hold for this code. Rust removes a folder that is only some program's working folder.
What blocks `Scratch` is a file that is still open, so the test holds one.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/fbbcc0ff` | WIN-PERF-AUDIT-2 lane | this entry | built on `68496886168c`, rebased on `aa43d2b51b` before its first push |

### Code review

Independent review by Claude Opus 5.6 (high), 2026-12-25: PASS, no P0 or P1. Of its six findings five are fixed: two
waits the discipline check refuses, an attach test that could skip itself unseen, two comments, and a test that could
leave its folder. The sixth is documented at `cli::run`: a cancel in the last second, while the output of a program that
is gone is still read, ends what that program left running. Unix does the same. The fixes had no second review.

## Verification Proofs

All on native Windows 11, rustc 1.95.0.

| Same commands, 14 crates | Base | Passed | Failed |
|---|---|---|---|
| Before | `68496886168c` | 3906 | 21 |
| After | `68496886168c` | 3935 | 5 |
| After, rebased | `aa43d2b51b` | 3979 | 6 |

- The 5 are the sandbox crate's 4 and the container half of the split test. The sixth came with #7318:
  `shell_policy::tests::ordinary_commands_stay_as_the_caller_decided` expects `/tmp/etc` to be an absolute path.
- Red first: before the fixes 10 new tests failed, each because a process outlived its program (8), the update was
  refused (1) or the folder stayed (1). Afterwards all pass.
- With `attach` put in a job on purpose, both attach tests fail. `attach_lets_the_daemon_start_and_stay` skips itself under
  `cargo test`, whose own job refuses breakaway, so it was run by starting the test program directly.
  `attach_runs_in_no_job_of_its_own` works in both.
- Load, `RUST_TEST_THREADS=4` with 12 busy processes on 16 cores: the process tests of cloud, service and engine-claude,
  50 runs each, 150 of 150 passed. The service ones ran 50 more times on the rebased code, with the added guard: 50 passed.
- `cargo clippy --all-targets -- -D warnings` on the 8 changed crates: clean. `cargo fmt --check` on them: clean.
- `check-ratchets`: pass, no cap changed. `check-discipline` on the branch: 0 findings. `check-layers.py`: 0 violations.

NOT RUN: Unix tests and Unix Clippy (this machine has no such target, and `claude/terminal.rs` is compiled on Unix only).
The packaged app. A real `ocx-child`, codex or grok: stand-ins and real git were used. A host under Task Scheduler: the
plan audit measured the nested jobs with a probe. An update onto a volume that really is read-only.

## Open Gaps

1. `goat2-sandbox` on Windows, 5 of its tests and 1 in `goat2-host-projects`. No lane owns them. In this order:
   `container_mounts.rs` should check `target` as a path inside the container, `policy/paths.rs` should take a `\\?\C:\`
   path, then the macOS profile tests and the `/tmp/etc` case need paths or a mark for their system.
2. An `ocx-child` launcher on PATH that is stopped during `attach` leaves the real attach running after GOAT gave the home
   lock back. The link's record stays uncertain. Next step: `ocx-child` could take a limit of its own.
3. A folder of a cloud start still stays behind when the host exits within the 5 s of retries, or when a process that was
   left running on purpose keeps a file in it open for longer.
4. Missing on Windows, not broken: page capture and saving into a workspace are refused, and stopping a running Codex cloud
   turn sends it no interrupt (`codex/follow.rs` does so on Unix only).
5. From part 1, still open: the slow resume in the cua driver, and a git folder path over 258 characters.
