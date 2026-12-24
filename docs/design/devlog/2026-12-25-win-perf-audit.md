# Windows CPU, process-leak and regression audit

## Goal

On Windows, GOAT leaves no process running after it stopped waiting for it, runs no loop that spins, and the
Files tab, attachments and `html.render` work as they do on macOS and Linux.

Work class: C3 (shared process helper, several crates). The attachment boundary fix is C4 (security).

## Baseline & Audit Evidence

Baseline `15405f31be2`, 2026-12-25, native Windows 11, Git for Windows 2.52.0, rustc 1.95.0. Everything below was
observed on that machine unless it says "read" (from code only).

### Confirmed product bugs

| # | Bug | Evidence |
|---|---|---|
| W1 | Files tab git status fails in every repository with a commit | `git_status.rs:99-105` passes canonical `\\?\C:\...` paths as `GIT_WORK_TREE`, `GIT_INDEX_FILE` and `GIT_OBJECT_DIRECTORY`. Git answers `fatal: bad object HEAD`, exit 128. The same command with plain paths exits 0. Six unit tests fail for this reason. |
| W2 | A git child that is timed out or cancelled keeps running | `git` on PATH is `cmd\git.exe`, a wrapper that starts the real `git.exe`. Killing the wrapper left `git.exe`, `sh.exe` and `sleep.exe` alive and stdout open 6.5 s later. `GroupGuard` (`goat2-engine-api/src/process.rs:174`) does nothing on Windows. |
| W3 | Because of W2 the Files tab limit is not a limit | `ignore_rules.rs:246` joins the stdout reader after the kill, and the surviving git holds that pipe. The blocking thread waits until git ends by itself. |
| W4 | Because of W2 a cancelled worktree command releases its repository lock too early | `worktree/git.rs` `ExitGate` lets go of the lock once the wrapper is gone, while the real git may still write. |
| W5 | Updater probes leave descendants on timeout | `runtime_install_windows.rs:440`, `live_backend.rs:266,538,637`, `live_backend_runtime.rs:33,82`, `live_backend_home.rs:42` rely on `kill_on_drop`, which ends one process (read; the mechanism is W2's). |
| W6 | The home folder and GOAT's data folder pass the attachment boundary | `agent_attachments.rs:106` passes canonical (verbatim) policy paths, `agent_files.rs:329` compares them with simplified ones, so `too_broad` and `in_goat_data` never match. `workspace_roots_that_are_too_broad_or_secret_are_dropped` fails with "home itself". |
| W7 | `html.render` refuses every local page file | `html_render/mod.rs:538` reads the canonical `\\?\` prefix as a network path. `local_image_inlining_preserves_magic_byte_and_internal_dir_and_nofollow_guards` fails. |
| W8 | Reading a folder says "permission denied" | `file_io.rs:851` cannot open a folder without `FILE_FLAG_BACKUP_SEMANTICS`, so the `is_file` check after it never runs. |

### Cost of the existing process-tree helper

`windows_job::resume_suspended` finds the child's thread with a system-wide thread snapshot. A full walk of 6,049
threads took 27 ms of CPU, measured from .NET. `git --version` through the wrapper takes 18.6 ms in all. Putting
every git read through the helper as it is would cost more CPU than git itself.

### Areas read and found clean

- ConPTY (`goat2-engine-api/src/conpty.rs`): suspended start, job before resume, one close per handle, the console closes
  on exit, kill and drop. No poll loop.
- Terminal pipe client and relay (`terminal/client.rs:229`, `terminal/tui.rs:84,640`): `ERROR_PIPE_BUSY` retries sleep
  20 ms and stop at a deadline. Readers end on EOF or any error.
- Background processes (`bg_process.rs`, `bg_process_supervisor.rs`): job before resume, dropped on exit, stop and
  timeout. Output tasks are bounded at 2 s and aborted.
- Service waits (`host_process.rs`, `service/windows/context.rs`, `service/windows/update.rs`, `lock_retry.rs`,
  `updater/files.rs`): every loop sleeps and has a deadline or a fixed number of tries.
- Sandbox (`windows_runtime.rs`, `windows_wfp.rs`): each handle and WFP engine session is closed once on every path.
- Keyed MCP store (`mcp/keys/windows.rs`): no wait loop at all. A locked file refuses the call.
- Folder watcher (`files/watch.rs`): one 2 s check while a folder is open, a 30 s reread on Windows, nothing when idle.
- Memory pressure watcher (`pressure_events_windows.rs`): waits without a timeout while memory is fine.

## Decisions

Plan, before any product change.

1. **One helper owns the tree.** Extend `goat2_engine_api::spawn_guard::ProcessTree`:
   - `spawn_std` for `std::process::Command`, which kills and reaps the child itself when the job fails, since std has no `kill_on_drop`.
   - `release`: clears kill-on-close, then closes the job, so what git left running on purpose after a normal exit goes
     on, as `GroupGuard::disarm` does on Unix.
   - `terminate`: ends the tree and keeps the job, so `alive` can confirm that it is empty (W4).
   - `tokio_output_in_tree`: as `tokio_output`, and dropping the future ends the tree. A normal exit releases it.
2. **Cheap resume.** `resume_suspended` calls `NtResumeProcess` on the child's own handle and falls back to the snapshot
   when that fails. Measured in Rust before and after. If it is not clearly cheaper, the snapshot stays and git reads
   get another design.
3. **Callers.** Files git reads, checkpoint git, worktree git, `goat2-host-mesh/src/vcs_refs.rs` and
   `goat2-host-projects/src/projects/named.rs` (W2 to W4), and the probes in W5. Unix keeps its process groups unchanged.
   Update installers stay unowned on purpose (`run_update_child`): stopping one midway breaks the install.
4. **Paths.** W1 gives git `verbatim::plain_path`. W6 compares drive and share prefixes by what they name, in
   `agent_files::below`, and the caller passes simplified paths too. W7 strips the verbatim prefix before the network
   check, so `\\?\UNC\` is still refused. W8 opens with `FILE_FLAG_BACKUP_SEMANTICS`.
5. **Tests first.** One failing Windows test per bug: a real `git` alias that sleeps, for each git runner, checks that the
   call returns within its limit and that the sleeping grandchild is gone. The grandchild proves it started before any
   deadline is armed. A second test checks that a process left behind by a normal exit survives `release`.

Checks: `cargo test` for engine-api, host-assets, host-checkpoint, host-worktree, host-mesh, host-projects,
host-service, host-ports, host-terminal, sandbox and pen-net on Windows, compared by test name with the baseline.
`cargo clippy` with `-D warnings` on the changed crates, `cargo fmt --check` and `pnpm check:ratchets`.

### Plan audit, round 1

Independent review by Claude Opus 5.6 (high), 2026-12-25, GO-WITH-FIXES with one blocker. Taken into the plan:

- Blocker: the raw temp folder check in W6 has the same mismatch (`agent_attachments.rs:123-130`). Temp roots join
  `BoundaryPolicy` as paths and are compared like the home folder, with a test through canonical spellings.
- Read-only git runners and `named.rs` close the tree when git exits, so a process holding the pipe cannot block the
  reader. Only the worktree and checkpoint runners, `gh` and the updater probes use `release`.
- The worktree lock goes only when git's processes are gone. The job is released in the arm that sees git exit, before
  the output drain, so a cancel during the drain does not end what git left running on purpose.
- W7 also needs the hard-link check on Windows, since page files become readable there.
- `fold_non_unix_path` (`file_io.rs:259`) folded the two spellings of a share to different names. Fixed with W6.
- Added callers: `gitlab/checkout.rs`, `forge/host/gh_cli.rs` and `forge/cli_credentials.rs`.
- Resume measured in Rust, 120 git calls each: snapshot 31 ms of CPU per call, `NtResumeProcess` 0.003 ms and no
  measurable CPU, no failures. A build was running at the time.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip |
|---|---|---|---|
| `goat/ef5b4b9f` | WIN-PERF-AUDIT lane | this entry | `08cb447b20` reviewed, then the review fixes |

### Code review

Independent review by Claude Opus 5.6 (high) of `08cb447b20`, 2026-12-25: PASS, no P0 or P1. All six findings are fixed
in the commit after it, which had no second review (the rule asks for one only after a P0 or P1):

- A terminated job reads as empty while its processes still close their files. `ProcessTree::terminate` now watches the
  processes themselves, and the worktree lock waits for them. The stricter test failed 20 of 20 runs before.
- `html.render` asks the open file where it is, so a folder swapped for a junction during the open is refused.
- `tokio_output_in_tree` releases the tree when its command exits, not when its output ends.
- The test fixture leaves no `sleep` behind, the profile test allows only the test kit's own folder, comments corrected.

## Verification Proofs

All on native Windows, on the final code unless a line says otherwise.

- Before the fix, the new tests failed: a git read with a 200 ms limit returned after 60 s, and every stopped git, probe
  and `gh` call left its process running. After it they pass in under a second.
- `cargo test` for terminal, service, assets, sandbox and pen-net (all targets) and engine-api, checkpoint, worktree,
  mesh, projects, ports and forge (`--lib`): no test failed that passed before. Failing tests went from 36 to 21, by
  name. Forge had no full run before the fix; its 847 tests pass.
- `cargo test -p goat2-engine-codex -p goat2-engine-acp --test windows_process_tree` and
  `-p goat2-engine-api --test windows_job_owner_exit`: pass (they use the new resume).
- Load, `RUST_TEST_THREADS=4` with 12 busy threads on 16 cores: the new process tests of 8 crates, 50 runs each, 400 of
  400 passed, on `08cb447b20`. The worktree lock tests ran 50 more times after the review fixes, without load: 50 passed.
- `cargo clippy --all-targets -- -D warnings` on the ten changed crates: clean. `cargo fmt`: applied per crate.
- `check:ratchets`: pass, no cap changed, `goat2-host-core` untouched. `scripts/check-layers.py`: 0 violations.

NOT RUN: any macOS or Linux build or test (no such target here; the reviewer read the `cfg` blocks). The packaged app.
`goat2-engine-claude` tests. Handle counts of a host over hours. A network data folder on a real share.

## Open Gaps

1. The same leak, not fixed here: `goat2-engine-claude/src/project_mcp.rs:273` (another lane's crate),
   `goat2-host-cloud/src/drivers` (`codex/cli.rs:199`, `codex/follow.rs:195`, `grok/send.rs:334`, `claude/terminal.rs:78`) and
   `opencodex_child_link/ocx.rs:50`, where an `attach` may start a process that must stay. Next step: `ProcessTree` in each.
2. The cua driver has its own copy of the slow resume (`goat2-host-cua/src/cua/driver/win_process.rs:284`).
3. 21 tests still fail on Windows, as they did before this work. Sorted by their failure message, not traced further:
   - 9 use Unix paths or macOS profiles: `volume_guard` (3), `macos::hardening_tests` (2), `egress_mounts_hardening`,
     `repo_map_policy`, `command_receipts`, `sandbox::tests::managed_egress_proxy`.
   - 7 cover what Windows does not have: `save_workspace_text` (2), the browser capture pipe and its cleanup (4), and
     interface listing for the page proxy.
   - 2 create a symlink, which needs a privilege. 1 writes to the Windows folder. 1 deletes a database it holds open.
   - `workspace_protect::tests::scratch_folders_are_exact_write_paths`: the path check answers "path must be absolute" for a
     `\\?\C:\` path. Look at this one first.
   Next step: mark each for its platform, so the Windows CI job can take these crates in.
4. A git folder path over 258 characters still reaches git in the verbatim form, and git fails there.
