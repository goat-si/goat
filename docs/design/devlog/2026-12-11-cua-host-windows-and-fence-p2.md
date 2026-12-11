# CUA host on native Windows, the started-session send fence and the late carry across restart

## Goal
`goat2-host-cua` builds, lints and passes its unit tests natively on Windows with no real P0/P1 left
in its Windows paths; a memory or capability change is never refused because an engine that was
never admitted is slow to stop (#5253 review P2); the #5240 review P2 (late Always allow carry lost
on restart) is settled.

## Baseline & Audit Evidence
Baseline `origin/goat2` 4a069f08b8 (2026-12-11), native Windows lane machine.

- Observed: `cargo clippy --locked -p goat2-host-cua --all-targets -- -D warnings` exit 0;
  `cargo test --locked -p goat2-host-cua --lib` 634 passed, 0 failed, 8 ignored.
- Inferred from code, then observed: `crates/goat2-host-core/src/core/actor/started.rs:56` took
  `send_fence_read()` and kept it across `EngineSession::shutdown()` in the stale-start branch
  (lines 85-95: memory reset pending, bot reset fenced, capability policy changed) and the
  host-shutting-down branch (lines 105-118; the guard was dropped only at line 215). A provider
  shutdown that waits made every `send_fence_pause()` (5 s bound) refuse its change. The new test
  `a_stale_start_shuts_down_its_engine_without_holding_the_memory_send_fence` failed on
  4e24e3a722 after 5.51 s (`clear_session_tests.rs:932`).
- Inferred from code: on Windows the McpStdio driver start
  (`crates/goat2-host-cua/src/cua/driver/stdio_start.rs`), used in production by the permissions
  probe (`crates/goat2-host-cua/src/cua/status.rs:333`, `CuaDriver::start`), spawned the driver
  running and assigned it to its kill-on-close job only afterwards. The embedded daemon start
  (`embedded_start.rs:35-97`) already starts suspended because the driver starts
  `cua-driver-uia.exe` early; a helper started before the assignment escapes the job and outlives
  the probe's stop. No deterministic RED: the window is a scheduling race.
- Audited without findings: `clipboard_owner.rs` (`GetClipboardSequenceNumber` 0 and a 32-bit
  wrap both fail closed through `finish_copy`/`settle_copy`), the cross-surface ownership in
  `engine/app_engine.rs` and `engine/gate.rs` (dispatch-time recheck), `win_process.rs` handle
  ownership and fail-closed liveness, `permissions/windows_preflight.rs` (an unreadable desktop
  and unknown elevation block), `helper/peer_lock.rs`, the `provision/installation.rs` lock file,
  and `desk_log/provenance.rs` (pure log logic, no platform paths).
- Inferred from code (#5240): late answers wait in `Actor::carried_cua_answers` (memory). The
  person's idle Stop (`core/actor/stop.rs:265-271` -> `resolve.rs:58-60`) drops waiting late
  approvals from memory and writes nothing to the log; the `answer:<id>` input stays queued.

## Decisions
- The started session's fence is released before both shutdowns of an engine that is not
  admitted: nothing in those branches delivers memory or registers the session afterwards.
- The Windows stdio start spawns with `CREATE_SUSPENDED`, joins its job, then resumes through
  `WinChildLifecycle::resume_suspended(pid)` (checks the owned handle's pid and each thread's
  owner; `ResumeThread` must return 1). A spawned driver without a pid now fails the start (it
  could never be resumed). Kept inside `goat2-host-cua` (lane file ownership), mirroring
  `crates/goat2-engine-api/src/windows_job.rs:66`.
- #5240: the restart boundary stays fail-closed (documented on `carry_late_answers`). A carry
  rebuilt from the log could not tell an approval the person stopped from one still waiting and
  would revive it; carrying across a restart first needs a durable record of the Stop's drop (a
  log contract change). The cost is one repeated question after a restart.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_fix-cua-host-windows-and-fence-p2` | CUA host lane | this entry | see PR (2026-12-11) |

## Verification Proofs
Native Windows, on a5c35bc8ac (code as reviewed):
- RED: `cargo test --locked -p goat2-host-bot --lib a_stale_start_shuts_down_its_engine_without_holding_the_memory_send_fence`
  on 4e24e3a722 -> FAILED (`a policy change was refused while a stale engine shutdown held the
  send fence`, 5.51 s).
- GREEN: `cargo test --locked -p goat2-host-bot --lib clear_session_tests` -> 10 passed, 0 failed.
- `cargo test --locked -p goat2-host-cua --lib` -> 635 passed, 0 failed, 8 ignored (adds
  `windows_suspended_driver_runs_only_after_its_resume_with_its_descendants_in_the_job`).
- `cargo clippy --locked -p goat2-host-cua --all-targets -- -D warnings` -> exit 0.
- `cargo fmt --check -p goat2-host-cua`, `-p goat2-host-core`, `-p goat2-host-bot` -> exit 0
  (a workspace-wide `cargo fmt --check` exceeds the Windows command-line limit, os error 206).
- Independent review (codex gpt-6.1-terra, high, read-only, on a5c35bc8ac): approve, P0=0 P1=0
  P2=0 P3=0. Noted: the Windows test covers the suspended start and descendant cleanup, not the
  full rmcp start path.

NOT RUN: `cargo test --workspace`; macOS/Linux runs of these changes; a live Windows permissions
probe against a real `cua-driver.exe`; a deterministic RED for the stdio job race.

## Open Gaps
- A late Always allow still does not carry across a host restart (by design, above).
