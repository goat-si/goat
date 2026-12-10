# 2026-12-10 Part 4 P4-Win-1: Windows ademark footprint and Windows acceptance sweep

Lane: P4-Win-1 (Part 4 Windows closing). Base: `origin/goat2` at `f48419252f`. Class: C2 (bench tooling, Windows-only
test fixes and one new Windows process-tree test; no production Rust changed). Machine: a Windows 11 25H2 lane PC,
16 logical cores, Windows PowerShell 5.1.26100; PowerShell 7.7.1 and Node 26.12.1 (the pinned engine) were unpacked
into the lane scratch folder for this run (checksums matched the published SHA-256), the system toolchain untouched.
The machine's own goat2-host service was never stopped or touched: every boot used a fresh scratch data dir and home.

## Audit of the base

- `scripts/bench/ademark/footprint.ts` returned null on Windows, so host-boot carried H1/H2 only there
  (`2026-12-10-p4-0-ademark-footprint-dry-run.md`). No branch or open PR covered it.
- The Windows acceptance suites had never been run on Windows 11 together; running them found 10 Windows-only test
  failures (below), all in tests. No production gap turned up.

## Changes

- `footprint.ts`: Windows reads `Win32_Process` through Windows PowerShell 5.1 by its System32 path,
  `-EncodedCommand` (no command-line quoting), `windowsHide`, 30 s timeout. The script prints numbers only: pid,
  parent pid, working set bytes, creation time (ms since epoch, UTC) and a console-host flag; never command lines
  or environments. Invariant culture, progress records off (else CLIXML lands on stderr).
  - Console hosts are left out of H3 and H4: Windows attaches a `conhost.exe` to every windowless console
    process (observed: the fake host's helper got one 31 ms after it started). Counting it would make H4 differ
    from macOS and Linux for the same tree.
  - Windows keeps a dead parent's pid in its children's rows and reuses pids, so a row whose recorded parent
    started after it is not that parent's child.
  - A table with any malformed line, or no rows, is unreadable (null), so a sample fails rather than undercounting.
- `run.ts`: an unreadable footprint now fails the sample on every OS (was: not on Windows). README updated.
- `run.test.ts`: Windows parse/tree tests, a live table read for the test process on every OS, and the fake-host
  boot asserts one helper and no surviving pid on Windows too.
- `crates/goat2-engine-api/tests/windows_job_owner_exit.rs` (new, Windows only): the A9 zero-orphan property for
  abrupt host death. The test binary re-runs itself as an owner that starts a child through
  `ProcessTree::spawn`; the child starts a grandchild with plain CreateProcess. After both prove they started (pid
  file), the owner is ended with TerminateProcess (no destructor, as a crash or hard kill), and the child and
  grandchild must exit within one shared 10 s deadline (waited on through process handles, so pid reuse cannot fool
  it). A drop guard kills and reaps the owner and ends any descendant still running on every path out of the test.

## Windows-only failures fixed (all in tests)

| Test | Cause | Fix |
| --- | --- | --- |
| `scripts/verify-electron-fuses.test.ts` symlink refusal | file symlink needs Developer Mode/admin (EPERM) | directory junction on Windows; lstat reports it as a symlink, so the packer's refusal is still exercised |
| goat2-host-ports `command_receipts` (2 tests) | `HOME` is unset on Windows | `goat2_engine_api::install_lock::user_home()` |
| goat2-host-core `mcp3b_contract_tests` turn diff | same | same |
| goat2-host-core `repository_keys`, `tool_images`, `dedupe_tests`, `wiring_scan_tests` | `std::fs::canonicalize` gives `\\?\` verbatim paths; the host publishes and git takes plain ones | `verbatim::plain_path`, as `mcp/part5_ops.rs` tests already do |
| goat2-host-core `external_mcp_session_tests` lazy proxy | lazy MCP start is Unix-only by design (`core/mcp_lazy.rs`) | on Windows assert the documented direct start, secret by env only |
| goat2-host-core `browser_helper_host_tests` code-mode switch | Windows hides goat_run until the sandbox probe is verified | record a verified probe first on Windows (the test is about the skill switch) |
| goat2-host-core `computer_use_install_tests` (clippy `-D warnings`) | two provisioners and their imports serve Linux-only tests: dead code elsewhere | gated `#[cfg(target_os = "linux")]` like their tests |

`cargo fmt --check` for the whole workspace cannot run on Windows (cargo passes every file to rustfmt on one command
line: os error 206); it was run per changed crate instead.

## Verification (this machine, branch head)

- `node --test scripts/bench/ademark/*.test.ts apps/desktop/scripts/write-build-info.test.ts scripts/verify-electron-fuses.test.ts scripts/release/desktop-fuses.test.ts`
  (Node 26.12.1): 76 tests, 75 pass, 0 fail, 1 skipped (a POSIX-shell fake-host test, skipped by design).
  `desktop-fuses.test.ts` covers `readWindowsAsarIntegrity` from `apps/desktop/scripts/windows-asar-integrity.ts`.
- Red first by mutation: removing the pid-reuse guard failed the Windows tree test; counting console hosts failed it
  and the live fake-host boot (H4 2). Before the fix the fuses test failed with EPERM on `symlink`.
- Live `run.ts --mode host-boot --dry-run --runs 5`: H1 97.9 ms, H2 101.9 ms, H3 116.5 MB, H4 1 (fake host,
  checks the harness only).
- Live `run.ts --mode host-boot --host-binary target/release/goat2-host.exe --runs 5` (release build of the base
  `f48419252f`; this branch changes no production Rust; scratch data dir and home per boot, default 1 s settle, not official: no clean-machine
  checklist): medians H1 191.4 ms, H2 193.2 ms, H3 54.6 MB, H4 0 (samples H1 255.4/193.1/190.9/188.9/191.4,
  H3 54.6/55.7/54.0/54.9/54.4). Every host left on stdin close; no scratch goat2-host survived (only the machine's
  service process remained).
- `cargo test -p goat2-engine-api`: 87 lib + the new A9 test pass. Red first by mutation: without
  `JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE` both survived the owner (`[false, false]`, failed at 10.2 s, nothing left
  running afterwards). Load proof on the final test: 50/50 runs with 16 busy loops on 16 cores, 72 s, every busy loop
  and test process reaped.
- `cargo test -p goat2-host-ports -p goat2-host-service`: 186 + 405 pass, 0 fail (service: 1 ignored), including the
  17 Windows MCP key ACL tests, the Windows updater/Job Object breakaway tests and the PowerShell quoting tests.
- `cargo test -p goat2-host-core --lib`: 1316 pass / 7 fail on the base; 1323 pass, 0 fail, 1 ignored after.
- `cargo clippy --locked --all-targets -p goat2-engine-api -p goat2-host-ports -p goat2-host-core -- -D warnings`:
  clean; `cargo fmt --check` per changed crate: clean.
- PowerShell 5.1 / 7: every Windows command the host sends starts `powershell.exe ... -EncodedCommand`, so the outer
  shell only passes base64. Observed: the same command line run from PowerShell 7.7.1 and from cmd.exe ran the
  script in 5.1 and delivered a synthetic data dir holding `&`, a space and a trailing backslash, trimmed and intact.
- `pnpm check:ratchets` exit 0 (host-core-src-lines 152078 <= 152090, unchanged; no ratchet raised),
  `node scripts/check-discipline.ts origin/goat2 HEAD` 0 findings.

NOT RUN: macOS/Linux runs of the changed bench code (the POSIX path is unchanged except that an unreadable table now
fails the sample there too, which it already did). NOT RUN: an official clean-machine Windows baseline. NOT RUN:
Windows PowerShell under Constrained Language Mode and 32-bit Node (System32 redirection gives 32-bit PowerShell,
which reads the same table).
NOT RUN: macOS/Linux builds of the cfg-gated `computer_use_install_tests.rs` (the gate matches the Linux-only tests
that use those items) and of the test-only host-core edits (each Windows branch is `cfg!(windows)` or a no-op
`plain_path` off Windows).

## Review (Codex gpt-6.1-terra xhigh, read-only)

- Round 1 on `f021e1c75b`: APPROVE, no P0/P1. P2 fixed: a malformed Windows table row was skipped, so a surviving
  root could give an understated footprint; the table is now refused (test added). Noted, no change: equal-millisecond
  pid reuse cannot be excluded by creation time; a 32-bit Node gets 32-bit PowerShell, which reads the same table.
- Round 2 on `3846e10e40` (final): APPROVE, no P0/P1. P2 fixed: the two 10 s waits were sequential (now one
  deadline); a failure before the kill left the owner running (now a drop guard reaps everything). P3 fixed: a
  synthetic test path in this entry read like a local path.
