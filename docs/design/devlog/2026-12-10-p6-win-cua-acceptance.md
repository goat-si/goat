# P6 Windows computer use: app engine, driver lifecycle and screen cell acceptance

## Goal
Audit and harden the Windows computer-use path on a live Windows 11 Pro 25H2 machine (build 26200):
the `goat2-host-cua` app engine and driver lifecycle, and the `goat2-screen-cell` /
`goat2-host-screen` containment, so refusals, driver-unavailable states, elevation and stop
barriers propagate honestly, and so the three crates' tests run green on Windows.

## Baseline & audit
- Baseline: `origin/goat2` at `5db29555e6` (2026-12-10). No open branch or devlog covered this.
- First native run, `cargo test --locked -p goat2-host-cua -p goat2-screen-cell -p goat2-host-screen`:
  goat2-host-cua 579 passed, 8 ignored; goat2-host-screen 397 passed, **12 failed**; with
  `--no-fail-fast` goat2-screen-cell had **100 failures in 4 targets** (goat_run 17, hardening 4,
  protocol 28, review_regressions 51).
- Audit findings (by reading code, then proven by the tests below):
  1. `crates/goat2-host-cua/src/cua/driver/win_process.rs`: `is_alive` read only the driver
     process's exit code. A process the driver started inside its kill-on-close Job Object (its UI
     Automation helper) that outlived the driver read as stopped, so `DriverKillHandle::is_alive`
     and the shutdown path in `driver/session.rs` confirmed a stop while that process still ran
     (until the last job handle closed). An exit code of 259 (`STILL_ACTIVE`) read as running forever.
  2. `crates/goat2-host-cua/src/cua/permissions/windows_preflight.rs`: elevation (ADR-0023) came
     only from the driver's answer; an elevated host passed readiness until a driver reported it.
     The merge also let a source "not elevated" stand in for a driver answer that left elevation out.
  3. `crates/goat2-host-screen`: both Windows `is_alive` checks mapped `WAIT_FAILED` to
     "exited" (`Ok(false)`); the Unix path returns the `try_wait` error, which the supervisor
     already handles separately.
  4. Test parity: the 12 goat2-host-screen failures were test scratch paths built from `HOME`,
     which Windows does not set. The 100 goat2-screen-cell failures are bare-binary protocol suites:
     on Windows the cell runs only inside the AppContainer and Job Object the host creates, and a
     bare binary refuses at boot (`TokenIsAppContainer`) by design.
- Checked and left alone: the screen cell's own Windows floor (`isolation/windows.rs`,
  `windows_policy.rs`) and the host's sandboxed spawn (`win_sandbox/platform/spawn.rs`: job limits
  set before the child runs, active process limit 1, no breakaway, UI limits, host-side token,
  job and mitigation verification) were already complete.

## Decisions
- Windows stop confirmation counts the whole Job Object (`QueryInformationJobObject`, basic
  accounting, `ActiveProcesses`), mirroring the macOS process-group check; a failed query reads as
  alive so the stop stays unconfirmed. `is_child_running` keeps watching only the driver process,
  now through `WaitForSingleObject` (`is_leader_running`). `attach_pid` asks for `SYNCHRONIZE`.
- `resolve_elevation`: any "elevated" from the driver, helper, driver source or the host's own
  token (`uipi::host_elevated`) blocks; when the driver answered without its elevation the answer
  stays unknown (fail closed) and no other "not elevated" replaces it.
- `process_alive_from_wait` maps the zero-timeout wait: running, exited, or an error.
- The four bare-binary screen-cell suites are `cfg(not(windows))` with the reason in each file. A
  new Windows test proves the boundary they hit; real Windows coverage of the sandboxed cell is in
  goat2-host-screen's `win_sandbox` tests. Test scratch paths use `std::env::home_dir()`.

## Branch & commits
- Branch `goat2_p6-win-cua-app-engine-acceptance`: `e14218a5c0` (fixes and tests), `c8efdbf992`
  (review R1 P2 elevation merge), `669660d532` (bounded wait without a polling sleep), plus this entry.

## Tests added (RED first where the behavior existed)
- `driver::tests::windows_job_liveness_counts_descendants_that_outlive_the_driver`: RED on the
  baseline (`lifecycle.is_alive()` false while the descendant ran), GREEN after; the stop then
  terminates the descendant.
- `driver::tests::windows_driver_exiting_with_code_259_reads_as_exited`: RED on the baseline
  (`assertion failed: !lifecycle.is_leader_running()`), GREEN after.
- `permissions::tests::windows_elevation_counts_the_hosts_own_token_before_the_driver_answers` and
  `windows_live_preflight_reads_the_hosts_own_elevation` (live token on this machine). The existing
  `windows_preflight_blocks_elevated_unknown_elevation_secure_desktop_and_disconnected_rdp` caught a
  fail-closed regression in the first draft of the merge, fixed before commit.
- `win_sandbox::tests::a_failed_cell_liveness_wait_is_an_error_not_an_exit` and
  `sandboxed_cell_job_keeps_kill_on_close_one_process_and_ui_limits` (reads the live cell job's
  limits from the host, then kills the cell and sees it exit).
- `goat2-screen-cell/tests/isolation.rs` `windows_bare_cell_refuses_to_run_outside_the_host_sandbox`:
  hello, then a fatal `TokenIsAppContainer` frame, no ready, no cell run, unsuccessful exit.

## Review
- R1, Codex `gpt-6.1-terra` xhigh, read-only, on `e14218a5c0`: no P0/P1. P2 elevation merge
  (source "elevated" ignored when the driver said "not elevated"; source "not elevated" accepted when
  the driver answered without elevation): fixed in `c8efdbf992` with cases. P2 screen-cell suites:
  kept as an open item below. GOAT 1 note: v1 guidance (`packages/v1/provider-core/src/server/
  builtinSkills/screenCodeSkillFiles.ts:129`, `computerUse.ts:106`) tells the agent to avoid
  elevated windows; this slice enforces host elevation and job liveness in code.

## Verification (live Windows 11 Pro 25H2, build 26200, rustc 1.95.0)
All observed on `669660d532` unless noted:
- `cargo test --locked --no-fail-fast -p goat2-host-cua -p goat2-screen-cell -p goat2-host-screen`:
  goat2-host-cua lib 583 passed, 0 failed, 8 ignored (was 579 + 8); goat2-host-screen lib 411 passed,
  0 failed, 1 ignored (was 397 passed, 12 failed); goat2-screen-cell 68 passed, 0 failed (main 35, cli 2,
  evaluation 10, hardening 5, isolation 12, notes 3, realm 1; goat_run, protocol and review_regressions
  compile to 0 tests on Windows).
- `cargo clippy --locked -p goat2-host-cua -p goat2-screen-cell -p goat2-host-screen --all-targets -- -D warnings`: exit 0.
- `cargo fmt -p goat2-host-cua -p goat2-host-screen -p goat2-screen-cell -- --check`: exit 0.
- `node scripts/check-ratchets.ts` (with `NODE_OPTIONS=--experimental-strip-types`, Node 22.14): exit 0;
  `rust-file-lines-over-1000` 136 / 136, `windows-visible-child`, `windows-readonly-sync`,
  `windows-split-paths` 0 / 0, `host-core-src-lines` 152018 / 152090 (`crates/goat2-host-core/src/` untouched).
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- No live GOAT host, service or data dir was touched; the tests use temp and scratch folders only.

NOT RUN: Linux and macOS runs of the changed tests (the screen-cell gates and the HOME change keep
those platforms' behavior; CI's fast Rust check compiles them). NOT RUN: CI's Windows lane (the three
crates are not in `WINDOWS_TEST_CRATES`). NOT RUN: a packaged-app run with the real bundled driver.

## Open
- Run the bare-binary screen-cell protocol suites on Windows through a sandboxed launcher (the
  host's `spawn_sandboxed` plus a stdio relay), or port their key cases to goat2-host-screen.
- `scripts/disk-preflight.sh` stops on Windows (`HOME` unset); this run checked free space with
  `Get-PSDrive` instead (767 GB free, floor 40 GB).
- `cargo fmt --all` exceeds the Windows command-line length (os error 206) in this workspace;
  per-package `cargo fmt -p` was used.

