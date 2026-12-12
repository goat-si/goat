# Windows installers and the channel pending OAuth store (#5546, #5567, #5569, #5574)

## Goal

Four Windows defects Devin E2E filed against `origin/goat2` are fixed and proven on native Windows:

- #5567: a fresh SSH Add Machine on Windows with a join code installs the host but silently skips `goat2-pen join`.
- #5546: an `install-goat2-server.ps1 -Binary` install leaves a `goat2` command that runs `goat2-host.exe` and
  answers every CLI command with exit 2.
- #5569: the Pen 2 installer `pen/install/install.ps1` rewrites the user Path as REG_SZ with every `%VAR%` entry
  expanded.
- #5574: the channel pending OAuth store fails at once when a scanner or reader holds its file without delete sharing.

## Baseline & Audit Evidence

Baseline `origin/goat2` at `4433615fea` (contains `a99696f0cc`, #5582). Native Windows 11 (build 26200), Windows
PowerShell 5.1.26100 (in-box `powershell.exe`), PowerShell 7.7.1 (portable copy in a scratch folder), Rust 1.95.

Observed RED on the baseline (scratch data, HKCU redirected to a scratch key with `RegOverridePredefKey`, the real user
Path compared before and after each run and unchanged):

- #5567, real Nightly `goat2-pen.exe` (`goat2-v0.1.0-nightly.20261212.2`), the installer's exact probe fragment under
  5.1: `probeCode=2`, `probeLen=445` (the file holds `goat2-pen.exe : usage: ...` plus the `NativeCommandError`
  record), `verified=False`. Under 7.7.1 the same fragment verifies (34 characters): the defect is 5.1 only. The whole
  installer (`-Binary`, `-Join`, real Pen on PATH) exits 0 with "Join skipped".
- #5546, real Nightly `goat2-host.exe` with `-Binary`: `goat2.cmd` names `versions\<v>\goat2-host.exe`;
  `goat2.cmd --version` and `--help` exit 2 (`goat2-host: unknown argument`).
- #5569, real `pen/install/install.ps1` with the real Pen behind a loopback relay stand-in: a REG_EXPAND_SZ
  `%USERPROFILE%\goat2-qa-path-a;C:\goat2-qa-path-b` became REG_SZ with the expanded profile folder. The tests also
  found that a Path of one entry gets the folder glued on without a separator (`C:\goat2-test-cC:\...\goat2-pen`),
  because `$userPath -split ';' | Where-Object` yields a string for one entry, and that a missing Path is created as
  REG_SZ.
- #5574: the new `#[cfg(windows)]` test fails with `Storage("rename pending OAuth store: ... (os error 5)")`.
- `pen_join_command` (the join for an installed, healthy host) already captured inline, but merged stdout into the
  probe: a binary printing the usage line on stdout and exiting 2 received the join code (new test, RED on baseline).

Inferred from code: `goat2-host` has no argv[0] dispatch (`crates/goat2-host/src/main.rs`), so a `goat2` launcher on
`goat2-host.exe` can never run the CLI. The host updater only switches to versions staged from a complete archive
(`crates/goat2-host-service/src/update/stage.rs` `check_required`, which includes `goat2.exe`), so its own `goat2`
fallback (`update/publish.rs` `windows_launcher_target`) is not reached by updates.

## Decisions

- #5567: both Windows join paths (the installer and `pen_join_command`) capture the probe with `2>&1` and compare only
  the error records, i.e. stderr, as the old `2> file` check meant to; stdout is ignored, the exact usage text and exit
  2 stay required, so no impostor receives the join code. Windows PowerShell 5.1 and 7.7.1 both give `ErrorRecord`
  objects for redirected native stderr (observed). The installer keeps `ErrorActionPreference = 'Continue'` around the
  capture: under `Stop` 5.1 throws `NativeCommandError` on the first stderr line (observed; 7.7.1 does not). Under the
  SSH shape (pipe stdio, no in-script redirection) 5.1 passes the join's own stderr through raw and the installer's
  `$joinCode` check applies (observed).
- #5567 under PowerShell 7.3+: a caller's `$PSNativeCommandUseErrorActionPreference = $true` adds an error record for
  the probe's exit 2, so the genuine Pen failed verification (observed with 7.7.1 and the real Nightly Pen). The
  installer turns the preference off around the probe and restores it; `pen_join_command` always runs in-box
  `powershell.exe` 5.1, which has no such preference.
- #5546: write `goat2.cmd` only for a version that has `goat2.exe`; with none, remove the `goat2.cmd` this installer
  wrote (marker checked, under `Invoke-LockRetry`) and say so. A foreign `goat2.cmd` still stops the install unchanged
  (both slots are checked before either changes, as before). `-SelfCheckShim` checks the host-only layout.
- #5569: read and write `HKCU\Environment\Path` raw and keep its kind, as `scripts/install-goat2-server.ps1` does.
- Settings-change broadcast (both installers): delete a fresh, never-existing user variable with
  `[NullString]::Value`. Observed under 5.1 and 7.7.1: one `WM_SETTINGCHANGE` with `lParam=Environment`, no variable
  written. `$null` is not enough: PowerShell passes it to a .NET string as `""`, which 7.7.1 stores as an empty
  variable (observed), so the old set-then-clear of `GOAT2_INSTALL_PATH_CHANGED` left that variable behind under
  PowerShell 7.
- #5574: replace through `goat2_host_secrets::store::replace_file` (v1 `lockedRenameRetry`, 100 ms x 20), as
  `bot/waits.rs` and `phones.rs` do. The test releases the held reader only after the write made its temporary.
- Tests: `#[cfg(windows)]` Rust tests (they run under `cargo test` on Windows) drive the real scripts under
  `powershell.exe` 5.1 with an Add-Type fixture program and HKCU redirected to a scratch key, so no case touches the
  machine's own Path, and check that no user variable besides Path is left. The scratch keys are volatile, so a killed
  run leaves nothing after the next sign-out.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_win-installer-oauth-store` | Windows installer lane | #5546, #5567, #5569, #5574 | see the PR (2026-12-13) |

## Verification Proofs

On the branch tip, native Windows:

- `cargo test -p goat2-host-service --lib ssh::host_prepare::windows` -> 22 passed, 0 failed (4 new end-to-end
  installer cases; each fails on the baseline scripts as listed above).
- `cargo test -p goat2-host-channels --lib` -> 232 passed, 1 failed: the failure is
  `unified_manager_tests.rs:2047`, which fails the same way on the baseline (a path under a regular file is NotFound
  on Windows, so `open()` succeeds); not touched here.
- Real-binary reruns after the fix, under 5.1 and 7.7.1: the installer verifies the real Pen ("Joining with
  ...goat2-pen.exe") and the real Pen answers the bogus test token; `-Binary` leaves no `goat2.cmd`; the Pen
  installer keeps REG_EXPAND_SZ and `%USERPROFILE%`; the redirected Environment key holds only Path.
- `cargo fmt --check` and `cargo clippy -p goat2-host-channels -p goat2-host-service --all-targets --locked -- -D warnings`
  on Windows -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- A-Gate (gpt-6.1-terra xhigh): PASS, no P0/P1; its P2s on the broadcast and the stdout merge are fixed here.
- C-Gate (xai/grok-4.7 xhigh, anthropic/claude-opus-5-5 xhigh): both PASS, no P0/P1. Their P3s on the volatile test
  keys and the PowerShell 7 native-command preference are fixed here; the rest are listed under Open Gaps.

NOT RUN: the automated tests under PowerShell 7 (the fixture compiler, Add-Type -OutputType ConsoleApplication, is 5.1
only; 7.7.1 was run by hand as above); a live SSH Add Machine with a real invite; the `pen/scripts/installcheck.ps1`
relay check (needs Go, not installed here).

## Open Gaps

1. P2 (A-Gate): the installer checks a launcher's marker, then replaces or now deletes it; a foreign writer between
   the two is not excluded. The same check-then-act exists for the replace path and `update/publish.rs`; closing it
   needs one lock shared by the installer and the updater.
2. P3: `scripts/install-goat2-server.sh --binary` still links `goat2 -> goat2-host` in the version folder, the same
   broken CLI on POSIX; the POSIX updater requires that alias, so changing it is a separate contract change.
3. P3: `unified_manager_tests.rs:2047` expects `open()` to fail for a path under a regular file, which only holds on
   Unix; `goat2-host-channels` is not in the Windows CI crate list.
4. P3 (C-Gate): `PendingChannelOAuthStore` holds its `std::sync::Mutex` across the Windows retry (up to about 2 s,
   only while another program holds the file), as `bot/waits.rs` does; move the write to `spawn_blocking` if it ever
   shows up.
5. P3 (C-Gate): the POSIX Pen probes (`scripts/install-goat2-server.sh`, `ssh/host_prepare/remote.rs`) still merge
   stdout into the check (`2>&1`); `2>&1 >/dev/null` would match the Windows paths.
6. P3 (C-Gate): both Windows installers compare raw Path entries, so a Path holding the install folder written as
   `%LOCALAPPDATA%\...` gets it once more in expanded form; compare the expanded entries too.
7. P3 (C-Gate): `update/publish.rs` `windows_launcher_target` still points `goat2` at `goat2-host.exe` when a switch
   target has no `goat2.exe`; no update target lacks it today (`required_entries`), so skip `goat2` there when one can.
