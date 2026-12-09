# Windows host updater and service hardening (#4763)

## Goal
Windows `goat2-host service install|status|restart|uninstall`, `goat2-host update`, remote Windows SSH upgrades and
`scripts/install-goat2-server.ps1` keep working on non-UTF-8 OEM code pages and non-ASCII profiles, across an
elevation boundary, under brief antivirus file locks, with differently cased paths, and without trusting PATH for
system tools (issue #4763).

## Baseline & Audit Evidence
Baseline `origin/goat2` `e3ba18d2d3` (the issue audited 3f0af70281e; the cited code is unchanged).

- Code page: `Context::xml` runs schtasks.exe /Query /XML and decodes stdout as UTF-8 or UTF-16
  (crates/goat2-host-service/src/service/windows.rs:186, service/task.rs:78); `process_executable` runs
  (Get-Process -Id N).Path with no output encoding (windows.rs:57), which also needs a handle a standard token cannot
  open on an elevated host.
- Locks: `rename_noreplace` (update/publish.rs:134) and the shim MoveFileExW (publish.rs:335) run once;
  `run_fresh_program` (update/stage.rs:306) and `default_binary_health_check` (service/updater.rs:1894)
  retry Linux ETXTBSY (26) only; rename-aside (updater.rs:1266) renames once and drops a failed restore;
  `Stage::drop` (stage.rs:12) ignores a failed removal.
- Job: `spawn_with_breakaway_fallback` (service/windows_detached.rs:30) drops breakaway on os error 5 even when the
  job kills its processes on close; `LiveUnmanaged::start` (update/run.rs:378) starts serve without --wait.
- Junction: `windows_stable::point` (service/windows_stable.rs:76) creates a folder, then sets the reparse point; a
  crash between them leaves an empty plain folder that `read` refuses forever.
- Case: `service::suffix` hashes the data dir text as typed (service.rs:193); host_process.rs compares host.json
  dataDir byte for byte (host_process.rs:612, 644, 748, 876); `owned_command` and `verify_xml_owned` compare the
  task command and UserId byte for byte (windows.rs:157, task.rs:397).
- PATH: `ProcessRunner` runs bare powershell.exe and schtasks.exe (task.rs:24) and curl (update/release.rs:162
  through systemd::ProcessRunner).
- SSH: the Windows activation runs service install inside the session (ssh/host_prepare_windows.rs:441) through the
  goat2-host.cmd shim, where cmd.exe splits an & in --data-dir (FIND_HOST, host_prepare_windows.rs:44).
- Lifecycle: `undo_install` returns early for a fresh install (windows.rs:582), Uninstall keeps the junction
  (windows.rs:646), `redirect_to_log` frees the console before opening the log (service/windows_console.rs:38).
- Installer: New-Item -Path / Get-ChildItem -Path on user paths; SetEnvironmentVariable('Path', ..., 'User') writes
  REG_SZ with %VAR% entries expanded; no zip ADS or reparse check; no lock retry on Move-Item and shim swaps.

## Decisions
Revised after plan audit round 1 (codex gpt-6.1-terra xhigh: reject, P1 1-5, P2 6-12); each change names its finding.

1. Task XML through the Task Scheduler COM API: one PowerShell query prints `absent` (HRESULT 0x80070002/3) or
   `xml:<base64 of UTF-16LE>`; base64 is ASCII in every code page. It replaces schtasks /Query /XML and task_exists.
   Every comparison (`self.xml()? != *original`, created readback) compares two COM reads, so both sides come from
   the same serializer; the full-definition comparison stays strict (audit P2-6). Any other failure refuses.
2. `process_executable` and `process_exited` use Win32 (OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION,
   QueryFullProcessImageNameW, GetExitCodeProcess). Only ERROR_INVALID_PARAMETER (no such pid) or an exit code other
   than STILL_ACTIVE means exited; access denied and every other failure stay errors (audit P2-7). The handle is an
   OwnedHandle. The existing PID/owner/instance checks around these calls stay as they are.
3. A crate helper `lock_retry` retries Windows 5/32/33 (never on Unix) on a bounded backoff (50 ms doubling to 1 s,
   11.55 s in all) with an injected sleeper, so tests use no real time. The existing Linux ETXTBSY (26) retries stay
   (audit P2-8). Used on raw io::Error values by the publish rename, the shim swap and rename-aside (both renames and the
   restore; a failed restore is now reported with both errors); on error text by run_fresh_program and the post-install
   health check. Stage::drop retries its removal and logs a leftover folder with tracing (it cannot return an error).
   The installer gets the same bounded retry around the version Move-Item and all three shim swaps (pen included).
4. Breakaway (audit P1-1, P1-2): `spawn_with_breakaway_fallback` keeps its behaviour. Instead the unmanaged update path
   (update/run.rs, `UnmanagedHost::preflight`) checks before it stops anything that a server it starts will not die with
   this process: not in a job, or a job that allows breakaway, or a job without JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE.
   A kill-on-close job without breakaway, or a job query that fails, refuses the update with nothing changed. The check
   is a pure decision over (in job, limit flags) tested on every OS plus a Windows-only query. `serve --wait` is not
   added: the stop already confirms the old pid exited (its store lock is free), and a waiting child would race the
   rollback start.
5. Junction (audit P2-9): a new junction is built at a sibling temporary name and renamed onto the link, so a crash
   never leaves a plain folder at the link. A plain empty folder already at the link (left by the old create-then-set
   order) holds nothing, so `read` answers None for it, `point` removes it and publishes the new junction, and
   `remove` deletes it. A non-empty folder, a file or another reparse point is still refused.
6. Path casing without renaming existing tasks (audit P1-3): the hash stays as it is. Every Windows entry that derives a
   task name or stable link (`dispatch`, `update`, `status_for_update`) first adopts the data dir spelling recorded in
   the description (`data-dir=<path>`, read as base64) of a `\GOAT 2\` task when it equals the given one ignoring case
   but not exactly. Exactly one such spelling is adopted; two or more different spellings refuse; a folder that does not
   exist adopts nothing; any other COM failure refuses. The description is a hint only: the adopted spelling then goes
   through the unchanged full ownership check (command, URI, --service-unit, arguments), so a foreign task with a
   matching description is still refused. host_process compares host.json dataDir and the /health dataDir with Windows
   path equality (ASCII case and plain/verbatim form) on Windows and exact bytes elsewhere; PID, owner and token checks
   are unchanged. The task Command (already in plain form) and Principal/LogonTrigger UserId compare ignoring case;
   arguments and every other element stay exact.
7. System tools by full path on Windows (audit P2-12): powershell.exe, schtasks.exe (task::ProcessRunner, so the
   service and the transient-task code in windows_detached.rs) and curl (update/release.rs passes the resolved path to
   systemd::ProcessRunner) resolve under GetSystemDirectoryW; no PATH fallback when the file is missing; Unix unchanged.
8. SSH (audit P1-4): FIND_HOST runs the goat2-host.exe a marked shim names: the shim's first line must be the installer
   marker and its command must match `"%~dp0..\versions\<version>\goat2-host.exe" %*` with a valid version, and the
   exe must exist; else goat2-host.exe (an .exe only) on PATH; never the .cmd. The Windows activation keeps the POSIX
   receipt contract: it makes `%LOCALAPPDATA%\goat2-host\activation\<run id>` (hex id, fails if it exists), writes an
   activate.ps1 there whose values are PowerShell-quoted, starts it with Win32_Process.Create (System32 PowerShell,
   `-File "<path>"`; a non-zero ReturnValue or no ProcessId fails at once), then waits up to 600 s for `code` (written as
   code.tmp then renamed), prints `out` on stderr and exits with the code (124 when it still runs). The Windows
   `activation_result_command` prints `ACTIVATION_CODE=<code|running|gone>` and removes the folder only after a code.
   That WMI-started processes survive the SSH session is the design assumption; it is listed under NOT RUN until a
   real Windows OpenSSH disconnect run proves it.
9. Lifecycle (audit P2-10): `undo_install` for a failed fresh registration deletes the task only when it still equals the
   created readback (after ensuring it is idle) and then goes on to restore the junction (the early return skipped it).
   Uninstall checks the stable link is this install's before deleting anything, deletes the task, then removes the
   link; an uninstall that finds no task still removes an owned leftover link, so a failed link removal is retried.
   `redirect_to_log` opens the log and NUL before it leaves the console.
10. Installer (audit P2-11): folders are created with [IO.Directory]::CreateDirectory and listed with -LiteralPath; the
    user Path is read from HKCU\Environment with DoNotExpandEnvironmentNames, its value kind kept (REG_EXPAND_SZ when
    new), and a settings change is broadcast; zip entries whose name holds ':' or whose attributes carry 0x400
    (reparse point) are refused, in addition to the existing traversal and symlink checks.

Scope: crates/goat2-host-service Windows service/update/SSH paths and scripts/install-goat2-server.ps1. Not touched:
fleet_updater*, runtime_install* (#4746-#4751), apps/desktop NSIS (#4764), manifest signing (#4762), systemd/launchd
(#4765).

Verification: red-first unit tests for every pure piece (COM XML parse, retry schedule and codes, breakaway decision,
junction leftover handling, Windows data dir equality and adoption, system tool paths, SSH activation and FIND_HOST
scripts, undo/uninstall sequences through the fake runner); cargo test -p goat2-host-service, fmt, clippy,
cargo check --target x86_64-pc-windows-msvc, pnpm check:ratchets, check-discipline. Real Windows runs (audit P1-5):
the Windows-only unit tests and the COM/Win32/WMI behaviour need a Windows machine; whatever cannot be run there is
listed under NOT RUN in this devlog and the PR.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_4763_windows_host_hardening | #4763 lane | this fix | see PR |

## Verification Proofs
Plan audit round 2 (reject, 2 P1) folded during Build: Context's own host dataDir comparisons use Windows path
equality (crates/goat2-host-service/src/service/windows.rs same_dir), and the spawn-time retry without breakaway
re-checks the job (windows_detached.rs spawn_with_checked_fallback). C-gate review round 1 (codex gpt-6.1-terra
xhigh, reject, 1 P1, 2 P2) fixed in eb3c40c1ba: fallback_verdict refuses any kill-on-close job once breakaway was
actually refused; pick_spelling refuses two spellings even when one is exact; fold_windows_case is one-to-one.
C-gate review round 2 (the last; reject, 1 P1, 1 P2) fixed after it, so not re-reviewed by that reviewer: an
enclosing job is invisible to QueryInformationJobObject, so inside a job the preflight starts a goat2-host version
probe with breakaway and continues only when IsProcessInJob (no job handle: every job) says it left all of them, and
the retry without breakaway is refused inside any job; on Windows, path equality uses CompareStringOrdinal ignoring
case (the one-to-one fold remains for other OSes and for the task XML UserId/Command fold).

Red first (each failed on the base behaviour, then passed): a_non_ascii_task_reads_back_under_an_oem_console
("invalid UTF-8 output"), rename_aside_reports_a_failed_restore, an_empty_folder_left_at_the_link_counts_as_absent,
a_failed_first_install_removes_its_task_and_junction, uninstall_removes_the_stable_path_junction,
a_placement_refusal_stops_nothing, a_host_reporting_another_case_of_the_data_dir_is_the_service,
a_task_naming_the_exe_and_account_in_another_case_is_owned,
a_closed_session_during_the_windows_activation_is_proven_by_its_receipt,
the_installer_uses_literal_paths_the_raw_user_path_and_lock_retries, and the round-1 review regressions.

Gates on the final head (macOS host):
- cargo test -p goat2-host-service: 481 passed, 0 failed, 1 ignored (ignored before this change).
- cargo clippy -p goat2-host -p goat2-host-service --all-targets -- -D warnings: clean.
- cargo clippy -p goat2-host-service --all-targets --target x86_64-pc-windows-msvc -- -D warnings: clean (ring's C
  build satisfied by scratch header stubs and an empty archiver; only the Rust is checked, nothing links).
- cargo fmt --all --check, pnpm check:ratchets (rust-file-lines-over-1000 230/230), node scripts/check-discipline.ts
  origin/goat2 HEAD (0 findings), python3 scripts/v1-lift.py --check (0 problems),
  node --test scripts/release/fetch-server-runtime.test.ts (3 passed).

NOT RUN: any Windows execution: the windows-only unit tests (windows_process, windows_system), Task Scheduler COM
queries, QueryFullProcessImageNameW across an elevation boundary, job limit queries, Defender lock timing, junction
rename, Win32_Process.Create surviving a Windows OpenSSH disconnect, and install-goat2-server.ps1 under Windows
PowerShell 5.1 (no Windows build machine or pwsh in this lane). Windows-target check of goat2-host (sqlite and zstd C
builds need a Windows sysroot; the PR's Fast Windows Rust check runs cargo xwin).

## Open Gaps
- Windows PowerShell 5.1 MAX_PATH during archive extraction is unchanged (needs a Windows run to measure).
- The stop wait still asks the Task Scheduler COM API for the EnginePID through PowerShell each poll; the old process
  check now uses Win32.
- Job limits are read for the job this process is in only; the breakaway probe covers enclosing jobs. An unmanaged
  update from inside a job that allows no full breakaway is now refused before anything stops.
- The task XML UserId/Command comparison folds case with Rust's one-to-one upper case, not NTFS's table (P2).
- The red run for the round-2 follow-up was not repeated separately: the changed fallback_verdict assertions
  (Some(BREAKAWAY_OK) and Some(0) now refuse) contradict the previous implementation by construction.
- The remote powershell.exe in SSH commands is resolved by the remote DefaultShell (cmd.exe, PowerShell or Git Bash
  expand environment variables differently), so it is not pinned to System32.
