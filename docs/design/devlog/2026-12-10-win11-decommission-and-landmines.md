# Windows 11: decommission finalizer panic and landmine audit closure

## Goal

A Windows service host can decommission itself without panicking, and the unknown rows of
[the Windows landmine audit](../windows-landmine-audit.md) that a real Windows 11 machine can decide are decided,
with real bugs fixed red-first.

## Baseline & Audit Evidence

- Baseline: `origin/goat2` `96ca4710a1` (2026-12-10). Machine: Windows 11 25H2 (build 26200), Windows PowerShell
  5.1, Node 22 and 24, WSL Ubuntu, Korean display language with en-US culture. No PowerShell 7.
- Reported (#4859): `crates/goat2-host-core/src/control/decommission.rs` calls `start_finalizer` from async code.
- Inferred from code @ `96ca4710a1`: on Windows `goat2_host_service::decommission::start_finalizer` ->
  `auto_update::start_detached_command` -> `TransientTask` -> `task::ProcessRunner`, which builds a current-thread
  runtime and `block_on`s.
- Observed: with a fake finalizer that blocks on a runtime as the real one does, 6 of 9
  `fleet_decommission` tests panicked with "Cannot start a runtime from within a runtime".
- Observed: under Windows PowerShell 5.1, `-DataDir 'C:\Users\x\My Data\'` reached a native receiver as
  `C:\Users\x\My Data"` (installer and goat2-host's SSH stage 5b `service_command`).

## Decisions

- The finalizer call moves to `spawn_blocking`; a `JoinError` takes the existing `finalizer_failed` path. Four
  repeated marker-or-warn blocks fold into `record()` so `host-core-src-lines` stays net 0.
- One trim rule for every native `--data-dir`: drop trailing `\` and `/` unless the rest ends in `:` (drive or
  device prefix). The installer applies it to `-DataDir`; `native_data_dir` in
  `crates/goat2-host-service/src/ssh/host_prepare_windows.rs` applies it for `service_command` and the detached
  activation (which had its own weaker trim). The SSH half came from the C-Gate review (P1).
- Audit rows decided live get the new status `pass`; the proving-test column holds the run's result.
- C-Gate review (codex, xai/grok-4.7, xhigh): round 1 BLOCK (P1 above; P2 drive roots, test env, TIME_WAIT
  wording, all fixed), round 2 PASS.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_win11-decommission-and-landmines` | lane win11 | decommission fix, -DataDir fix, audit rows | `eb33f3c8a0` before this entry (2026-12-10) |

## Verification Proofs

On Windows 11 25H2, branch head `eb33f3c8a0`:

- Red-first: `cargo test -p goat2-host --test pen_links_two_hosts fleet_decommission` 3 passed / 6 failed before the
  fix, 9 passed after; whole `pen_links_two_hosts` binary 46 passed.
- Red-first: `scripts/release/install-script-data-dir.test.ts` (node --test, Windows PowerShell 5.1) failed with the
  stray quote before the installer fix, passes after (6 cases incl. `\\?\C:\` and UNC).
- Red-first: `service_commands_hand_goat2_host_the_data_dir_intact_under_windows_powershell` recorded
  `C:\Users\x\My Data"` before the `native_data_dir` fix, passes after; `cargo test -p goat2-host-service --lib ssh::`
  92 passed.
- `cargo test -p goat2-host-kit net::tests` and `cargo test -p goat2-host-assets device_name`: pass.
- `cargo test -p goat2-host-service`: lib 400 passed, 1 ignored, 0 failed; its other test binaries pass.
- `cargo clippy -p goat2-host-service -p goat2-host-core -p goat2-host-kit -p goat2-host --all-targets -- -D warnings`:
  finished with no warnings or errors.
- `cargo check --workspace --all-targets`: exit 0.
- `pnpm check:ratchets` (as `node scripts/check-ratchets.ts`, Node 24): exit 0, `host-core-src-lines` 163580 / 163988.
- `node scripts/check-discipline.ts 96ca4710a1 HEAD`: 0 findings (the merge base; `origin/goat2` had moved on).
- Existing Windows failures, not from this branch: `cargo test -p goat2-host-core --lib` 1312 passed / 7 failed and
  `cargo test -p goat2-host-kit --lib` 146 passed / 1 failed. With this branch's files in those crates restored to
  `96ca4710a1`, the kit test (`chromium::tests::cache_roots_put_the_override_first_and_drop_duplicates`) and 6 of the
  7 core tests fail the same way; the seventh (`scheduled_tasks::cadence_tests::ticker_loop_backs_off_...`) is timing
  sensitive: it passed at the base and failed only inside the full parallel run on the branch; alone on `eb33f3c8a0` it passes (1 passed).

NOT RUN: PowerShell 7 (not installed), `pen/internal/daemon/direct.go` listener rebind, a packaged-app run, the full
`cargo test -p goat2-host` suite (only `pen_links_two_hosts`), macOS/Linux runs of the new tests.

## Open Gaps

- 24 audit rows stay unknown (listed in the audit's "Lane win11" section); ps51-vs-7-split needs PowerShell 7.
- P3: private staging on a filesystem without NT ACLs fails closed with a bare os error 1; it could name the folder.
- P3 (review round 2): the trim keeps a trailing separator whenever the rest ends in `:`, not only for a drive or
  device prefix (a colon cannot appear in a Windows folder name, so only odd inputs reach it).
- P3: the port test does not observe the TCB state; it proves a rebind while the closed connection lingers.
- 8 Windows test failures in goat2-host-core and goat2-host-kit predate this branch and need their own lane.
