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
PowerShell 5.1.26100 (in-box `powershell.exe`), Rust 1.95.

Observed RED on the baseline (scratch data, HKCU redirected to a scratch key with `RegOverridePredefKey`, the real user
Path compared before and after each run and unchanged):

- #5567, real Nightly `goat2-pen.exe` (`goat2-v0.1.0-nightly.20261212.2`), the installer's exact probe fragment:
  `probeCode=2`, `probeLen=445` (the file holds `goat2-pen.exe : usage: ...` plus the `NativeCommandError` record),
  `verified=False`. The whole installer (`-Binary`, `-Join`, real Pen on PATH) exits 0 with "Join skipped".
- #5546, real Nightly `goat2-host.exe` with `-Binary`: `goat2.cmd` names `versions\<v>\goat2-host.exe`;
  `goat2.cmd --version` and `--help` exit 2 (`goat2-host: unknown argument`).
- #5569, real `pen/install/install.ps1` with the real Pen behind a loopback relay stand-in: a REG_EXPAND_SZ
  `%USERPROFILE%\goat2-qa-path-a;C:\goat2-qa-path-b` became REG_SZ with the expanded profile folder. The new test also
  found a second defect in the same lines: a Path of one entry gets the folder glued on without a separator
  (`C:\goat2-test-cC:\...\goat2-pen`), because `$userPath -split ';' | Where-Object` yields a string for one entry.
- #5574: the new `#[cfg(windows)]` test fails with `Storage("rename pending OAuth store: ... (os error 5)")`.

Inferred from code: `crates/goat2-host-service/src/ssh/host_prepare_windows.rs` `pen_join_command` already captured
the probe inline (`2>&1`, each record read back as its line); only the fresh-install path in
`scripts/install-goat2-server.ps1` used `2> file`. `goat2-host` has no argv[0] dispatch
(`crates/goat2-host/src/main.rs`), so a `goat2` launcher on `goat2-host.exe` can never run the CLI. The host updater
only switches to versions staged from a complete archive (`crates/goat2-host-service/src/update/stage.rs`
`check_required`, which includes `goat2.exe`), so its own `goat2` fallback (`update/publish.rs`
`windows_launcher_target`) is not reached by updates.

## Decisions

- #5567: capture the probe inline as `pen_join_command` does, under `ErrorActionPreference = 'Continue'` (under
  `Stop` the first native stderr line throws `NativeCommandError` in 5.1, observed). The exact usage text and exit 2
  stay required, so an impostor binary never receives the join code. Under the SSH shape (pipe stdio, no in-script
  redirection) 5.1 passes the join's own stderr through raw and the installer's `$joinCode` check applies (observed).
- #5546: write `goat2.cmd` only for a version that has `goat2.exe`; with none, remove the `goat2.cmd` this installer
  wrote (marker checked, under `Invoke-LockRetry`) and say so. A foreign `goat2.cmd` still stops the install unchanged
  (both slots are checked before either changes, as before). `-SelfCheckShim` checks the host-only layout. The POSIX
  installer's `goat2 -> goat2-host` alias and the updater fallback are unchanged (out of scope, see Open Gaps).
- #5569: read and write `HKCU\Environment\Path` raw and keep its kind, as `scripts/install-goat2-server.ps1` does;
  broadcast the change by setting and clearing `GOAT2_PEN_PATH_CHANGED` (`build.sh` rewrites the prefix for Dev).
- #5574: replace through `goat2_host_secrets::store::replace_file` (v1 `lockedRenameRetry`, 100 ms x 20), as
  `bot/waits.rs` and `phones.rs` do.
- Tests: `#[cfg(windows)]` Rust tests (they run under `cargo test` on Windows) drive the real scripts under
  `powershell.exe` 5.1 with an Add-Type fixture program and HKCU redirected to a scratch key, so no case touches the
  machine's own Path.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_win-installer-oauth-store` | Windows installer lane | #5546, #5567, #5569, #5574 | see the PR (2026-12-13) |

## Verification Proofs

On the branch tip, native Windows:

- `cargo test -p goat2-host-service --lib ssh::host_prepare::windows` -> 21 passed, 0 failed (the 3 new installer
  cases included; they fail on the baseline scripts as listed above).
- `cargo test -p goat2-host-channels --lib` -> 232 passed, 1 failed: the failure is
  `unified_manager_tests.rs:2047`, which fails the same way on the baseline (a path under a regular file is NotFound
  on Windows, so `open()` succeeds); not touched here.
- Real-binary reruns after the fix: the installer prints "Joining with ...goat2-pen.exe" and the real Pen answers the
  bogus test token; `-Binary` leaves no `goat2.cmd` and `goat2-host.cmd version` exits 0; the Pen installer keeps
  REG_EXPAND_SZ and `%USERPROFILE%`.
- `cargo fmt --check` and `cargo clippy -p goat2-host-channels -p goat2-host-service --all-targets --locked -- -D warnings`
  on Windows: see the PR.

NOT RUN: PowerShell 7 (`pwsh` is not installed on this machine); a live SSH Add Machine with a real invite; the
`pen/scripts/installcheck.ps1` relay check (needs Go, not installed here).

## Open Gaps

1. P3: `scripts/install-goat2-server.sh --binary` still links `goat2 -> goat2-host` in the version folder, the same
   broken CLI on POSIX; the POSIX updater requires that alias, so changing it is a separate contract change.
2. P3: `unified_manager_tests.rs:2047` expects `open()` to fail for a path under a regular file, which only holds on
   Unix; `goat2-host-channels` is not in the Windows CI crate list.
