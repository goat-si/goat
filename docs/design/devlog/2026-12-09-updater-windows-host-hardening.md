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
1. Task XML through the Task Scheduler COM API: one PowerShell query prints `absent` (HRESULT 0x80070002/3) or
   `xml:<base64 of UTF-16LE>`; base64 is ASCII in every code page. It replaces schtasks /Query /XML and task_exists.
2. `process_executable` and `process_exited` use Win32 (OpenProcess with PROCESS_QUERY_LIMITED_INFORMATION,
   QueryFullProcessImageNameW, GetExitCodeProcess): no PowerShell, readable across elevation, no polling storm.
3. A crate helper `lock_retry` retries only Windows 5/32/33 (never on Unix) on a bounded backoff (50 ms doubling to
   1 s, about 10 s in all) with an injected sleeper, so tests use no real time. Used by the publish rename, the shim
   swap, rename-aside (both renames and the restore; a failed restore is now reported), run_fresh_program, the
   post-install health check and Stage::drop. The installer gets the same bounded retry around Move-Item and shim swaps.
4. Breakaway: on os error 5 the fallback runs only when the job does not set JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE; a job
   that kills on close, or a job query that fails, refuses with a clear error. `LiveUnmanaged::start` passes
   `serve --wait` so the new server waits for the old one's store lock.
5. Junction recovery: an empty plain folder at the stable link (no reparse attribute) counts as absent; `point`
   reuses it and `remove` deletes it. A non-empty folder or another reparse point is still refused.
6. Path casing without renaming existing tasks: the hash stays as it is. On Windows, dispatch/update first adopt the
   data dir spelling recorded in an existing \GOAT 2\ task (its description `data-dir=<path>`, read as base64) when
   it equals the given one ignoring case, so c:\x and C:\X find the same task and junction. host.json dataDir and task
   Command/UserId comparisons ignore case on Windows only.
7. System tools by full path on Windows: powershell.exe, schtasks.exe and curl resolve under GetSystemDirectoryW
   (WindowsPowerShell\v1.0\powershell.exe, schtasks.exe, curl.exe); unchanged on Unix.
8. SSH: FIND_HOST runs the goat2-host.exe the shim names (no cmd.exe parsing); the Windows activation starts detached
   through Win32_Process.Create (outside the SSH session's job) with a run folder and exit code receipt, read by a
   Windows activation_result_command, mirroring the POSIX receipt.
9. Lifecycle: a failed fresh install deletes exactly the task it created and the junction it made; Uninstall removes the
   owned junction; redirect_to_log opens the log before leaving the console.
10. Installer: -LiteralPath wherever a user path is passed; the user Path is read raw from HKCU\Environment and written
    back as REG_EXPAND_SZ (unexpanded); zip entries with ':' or the reparse attribute (0x400) are refused.

Scope: crates/goat2-host-service Windows service/update/SSH paths and scripts/install-goat2-server.ps1. Not touched:
fleet_updater*, runtime_install* (#4746-#4751), apps/desktop NSIS (#4764), manifest signing (#4762), systemd/launchd
(#4765).

Verification: red-first unit tests for every pure piece (COM XML parse, retry schedule and codes, breakaway decision,
junction leftover detection, case-insensitive data dir matching and adoption, system tool paths, SSH activation and
FIND_HOST scripts, undo/uninstall sequences through the fake runner); cargo test -p goat2-host-service, fmt, clippy,
cargo check --target x86_64-pc-windows-msvc, pnpm check:ratchets, check-discipline.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_fix_4763_windows_host_hardening | #4763 lane | this fix | see PR |

## Verification Proofs
Pending (Build/Check phases).

## Open Gaps
- Windows PowerShell 5.1 MAX_PATH during archive extraction is unchanged (needs a Windows run to measure).
