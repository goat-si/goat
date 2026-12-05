# goat2_win_forge_acp_tests: Windows reds in goat2-host-forge and goat2-engine-acp

Status 2026-12-05: fixed on two branches. Test-only fixes are on `goat2_win_forge_acp_tests`. Product fixes are on
`goat2_win_forge_fetch`, stacked on the test branch because its red test uses the test branch's `test_home()`.
One product gap is left open (C below).

## Source

- Base red: probe run 47519475845 (origin/goat2 834aff3dd2 plus the probe workflow). goat2-host-forge lib: 209 passed,
  46 failed. goat2-engine-acp integration tests do not compile (`std::os::unix` at `tests/probe_instance.rs:613`).
  Earlier list: 47517151912 (lane goat2_win_rooted_paths).
- Fetch diagnosis: run 47519485741 (the failing fetch's error printed).
- ACP per test binary (5 min cap each): run 47526935984.

## A) Test assumptions (branch goat2_win_forge_acp_tests, test-only)

| Failure | Count | Cause | Fix |
|---|---|---|---|
| forge `pr_checkout_tests.rs:23`, `pr_writes_tests.rs:19`, `helper.rs` credential_writer_tests `scratch()`, `tests.rs:1373` | 43 | `HOME` unwrapped; Windows sets only `USERPROFILE` | `forge::test_home()`: HOME, then USERPROFILE, the host's order (`home_path::expand_home_path`) |
| forge pr_writes tests (revealed once the HOME panic was gone) | 12 | `"/repo"` / `"/other"` have no drive, so they are relative on Windows; the host rightly refuses them ("cwd must be an absolute path") | `abs(name)`: `C:\name` on Windows |
| forge `temporary_index_preserves_source_timestamp` | 1 | `set_times` on a read-only `File::open` handle (Access denied on Windows); product `copy_index` opens for write | open the source for write |
| acp `tests/probe_instance.rs:613`, `tests/engine.rs` `registry_post_settle_wake` | compile | `std::os::unix::fs::symlink` to name the mock CLI `agy` | Windows copies the mock to `agy.exe`, which the product recognises (`AntigravityInstallation::external`) |
| acp `spawn_failure_shows_home_as_tilde` | 1 | `HOME` expected; `~/` separator | HOME, else USERPROFILE (as `stderr::home_directories`); `~` plus the OS separator |
| acp `no_inspector.rs` (3) | 3 | child env was only `PATH=/usr/bin:/bin`; node aborts at start without `SystemRoot` (CSPRNG assert). The host hands probes its own environment (`instance_environment`) | the Windows child env carries SystemRoot and PATH |
| acp lib `resolution_prefers_custom_then_runtime_then_agy`, `antigravity_probe_sets_can_logout_...` | 2 | an extensionless `agy` is not a program on Windows (PATHEXT) | `agy.cmd` on Windows |
| acp lib `package_manager_paths_must_be_one_absolute_line` | 1 | `/x/lib/node_modules` is relative on Windows; the product rightly refuses it | `C:\x` on Windows |
| acp lib `the_goat1_homes_follow_v1` | 1 | `/srv/goat` GOAT_HOME is relative on Windows; the product rightly drops it | `C:\srv\goat` on Windows |
| acp lib `an_unreadable_goat1_home_is_retried_later` | 1 | ENAMETOOLONG is Unix; a long Windows path is only "not found" | a name with `<` (ERROR_INVALID_NAME) on Windows |
| acp `short_stderr_without_newline_reaches_the_exit_reason` | 1 (hang) | see C | `#[cfg(unix)]` |

## B) Product bugs (branch goat2_win_forge_fetch)

1. **Background upstream fetch never worked on Windows** (forge `isolated_fetch_updates_behind_count...` Failed, and
   the `vcs_broadcaster` automatic fetch test timing out). `resolve_common_dir` canonicalizes, which gives a verbatim
   `\\?\C:\...` path on Windows, and `git --git-dir \\?\C:\...\.git count-objects -v` fails with "not a git repository"
   (run 47519485741). So the behind count never refreshed for Windows users. Fix: `run_isolated_status_fetch` hands git
   the plain form of the same folder. `plain_path` / `simplify_verbatim` move from goat2-host-testkit into production
   `goat2_host_worktree::verbatim`. GOAT 1 never produced verbatim paths (Node's `path.resolve` is lexical).
2. **PR checkout worktree scratch folder on Windows**: `pr_checkout.rs:911` passed `home: HOME` to `create_worktree`.
   That is None on Windows, so the new worktree's GOAT_SCRATCH went beside the data dir's `worktrees` instead of
   `~/.cache/goat2/scratch`, and `~/` in `core.hooksPath` was not expanded. Production reaches it on every PR checkout
   that creates a worktree. Fix: `home_path::host_home()` (HOME, else USERPROFILE; v1 `os.homedir()`). The red test is in
   `fork_worktree_is_reused_and_preserves_same_named_branch`. The same `var_os("HOME")` pattern is still in host-core
   (`worktree/restore.rs`, `worktree/wiring.rs`, `mcp/part5_ops.rs`) and `goat2-host-projects` `service.rs:118`.
   Those are outside this slice.

## C) Open product gap (not fixed here)

On Windows, an ACP agent child that keeps the agent's stderr open (the mock's `GOAT_ACP_STDERR_HOLDER`) is never ended:
`process.rs` ends only the direct child there ("Job Objects are Part 2"). The stderr reader never sees EOF and the
session never reports `Exited`. On Unix the process-group kill ends the holder. Fixing it needs a Job Object for ACP
agents (process spawning, full review). Until then `short_stderr_without_newline_reaches_the_exit_reason` is Unix only.
