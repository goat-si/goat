# CUA Deadlock Self-Recovery & `run_steps` Batch Hardening

## Goal
Eliminate permanent Computer Use input deadlocks after in-driver watchdog timeouts (`ax_perform_timeout` / `desktop_busy` / `lock_timeout` / `input_busy` / `capture_backend_stalled`), make `McpStdio` driver teardown hang-proof when a wedged driver blocks stdin EOF, and fix the 100% `invalid_action_target` failure in `CuaAppEngine::call_press_key_batch` along with every verified sibling CUA schema/batch/recovery bug against `cua-driver-rs-v0.73.1-goat.6`.

## Baseline & Audit Evidence
- **Baseline commit**: `b2456a140db` (`origin/goat2`), audited 2026-12-07.
- **Upstream reference**: `goat-si/goat-cu` tag `cua-driver-rs-v0.73.1-goat.6` (read-only audit).
- **Bug 1 (P0 — Permanent Input Deadlock)**:
  - *Reported* (live macOS Calculator run on `dea308cda071`): `app.click({ id: "AllClear" })` timed out at `5,026 ms` returning `unknown_outcome`; every subsequent effecting call hung `5,006-5,020 ms` returning `unavailable` (`outcome: "not_sent"`), while reads succeeded in `13-137 ms`.
  - *Inferred from upstream code*: in `goat-si/goat-cu@cua-driver-rs-v0.73.1-goat.6`, `cua-driver-core/src/tool.rs:3040-3085` and `desktop_lease.rs:78-95,598-642,821-847` bind `flock(LOCK_EX)` on `desktop-input.lock` into `WorkerHold` cloned onto `spawn_blocking` threads (`platform-macos/src/tools/click.rs:938,1034,3232-3259`). When `CLICK_PERFORM_WATCHDOG` (5s) fires, dropping the `JoinHandle` detaches the OS thread while leaving `flock(LOCK_EX)` and `BackgroundMutationLease` held forever; subsequent mutating calls contend for 5s and return settled `code: "desktop_busy"`.
  - *Observed in GOAT 2*: `crates/goat2-host-cua/src/cua/engine.rs:2608-2618` (`record_driver_call_outcome`) only armed `timeout_suspect` on host-side `is_driver_call_timed_out` (12s) and treated settled driver wedge errors as healthy calls (`answered_calls_in_generation += 1`, `zero_rt_consecutive_crashes = 0`). Furthermore, `crates/goat2-host-cua/src/cua/driver.rs:4684-4744` (`CuaDriver::shutdown`) awaited `client.cancel().await` without a grace bound before killing the process group.
- **Bug 2 (P1 — `call_press_key_batch` `invalid_action_target`)**:
  - *Reported*: `await Promise.all(["2", "3"].map(k => app.press(k)))` failed 100% on step 0 with `invalid_action_target`.
  - *Observed*: `crates/goat2-host-cua/src/cua/engine.rs:11904-11930` emitted typed `target: { kind: "window", pid, window_id }` inside each step AND top-level `pid`/`window_id` on `run_steps`. Upstream `batch_tools.rs:2312-2318` (`needs_lookup`) checks only `args.get("pid").is_some()`, injects flat `pid`/`window_id` into step `args`, and `action_target.rs:54-61` rejects `target` combined with `pid`/`window_id`.
- **Sibling findings fixed in GOAT 2**:
  - **B4 (P1)**: `crates/goat2-host-cua/src/cua/desktop/input_plan.rs:494-544` forwarded `delivery_mode` on macOS `set_value` despite `platform-macos/src/tools/set_value.rs:96-114` declaring `additionalProperties: false` without `delivery_mode` (Windows/Linux schemas accept it and are preserved).
  - **B5 (P1)**: `call_press_key_batch` previously used `?` early returns after writing pre-attempt audit records and mutating `bound`/`cell_trackers`.
  - **B6 (P1)**: `call_press_key_batch` synthesized `step_envelope` without parent `effect`/`status`, causing `desktop_busy` to downgrade to `Ok(PassThroughRefusal)` instead of `Err(unavailable)`.
  - **B7 (P1)**: `call_press_key_batch` did not exclude shifted-symbol keys (`batch_tools.rs:87-123` rewrites them to `type_text`), `holdMs`, or `settle`/`waitForSettle`.
  - **B8 (P1)**: `dispatch_live_input`, `LaunchVia::request`, `ObserveVia::note_reply`, `confirm_by_tree`, `list_menu_bar_extras`, and `LiveDriverCaptureBackend::capture_window` missed wedge/timeout tracking (and `dispatch_live_input` locked `self.inner` unbounded).
  - **B9 (P1)**: Upgraded remaining `self.driver(...)` call sites to `driver_for_thread(..., Some(&ctx.thread), ...)` while preserving immediate `timeout_suspect` recycle (so stale-coordinate/screenshot generation guards cannot be bypassed while another thread sleeps in `waitFor`, which already aborts on `timeout_suspect`).
  - **B10/B11 (P2)**: Capped `cell_trackers` in `call_press_key_batch`, used per-step/`0` (`not_run`) durations on terminal batch audit records, and updated `input_log::input_kinds` to inspect `run_steps` step tools.

## Decisions
- Preserve zero-mutation-replay (`Effect::Unknown` / `possibleCommit: true` never retried), positive-exit proof (`unconfirmed_stop_fence`, including keeping `has_process_handle() == false` for shared helper sessions so `shutdown()` never bypasses `cancel_ok`), `user_in_control` / `InFlightGuard` / crash-loop cooldown (`CRASH_LOOP_THRESHOLD = 3`, `RESPAWN_CAP_MAX = 6 / 60s`), and existing C1 `capped_input_rpc_deadline` (12s + `duration_ms`).
- Never inherit parent `effect: "refused"` / `status: "refused"` onto a `run_steps` step report when either step or parent carries a possible-commit signal or the step code is not a known pre-dispatch refusal.
- Treat `desktop_busy` and `input_busy` as threshold-2 `LockContended` refusals (matching GOAT 1 transient-retry semantics) and reset `consecutive_desktop_busy` ONLY on a successful non-error mutating call (never on read-only calls, which bypass `desktop-input.lock`).
- Omit `delivery_mode` for `set_value` on macOS only (`cfg!(target_os = "macos")`) so Windows/Linux `set_value` foreground delivery continues working unchanged.
- Defer upstream `goat-cu` `0.73.1-goat.7` fixes (non-detached lease release on watchdog timeout + target-aware `batch_tools::needs_lookup`) to a companion upstream PR after owner approval.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_cua_deadlock_and_batch_hardening` | Pure Neon CUA Hardening lane | CUA deadlock self-recovery, hang-proof `McpStdio` shutdown, `run_steps` batch schema & sibling hardening | pending local review & push (2026-12-07) |

## Verification Proofs
- Red-First baseline (7 new regression tests before fixes): `cargo test -p goat2-host-cua --lib -- <7 tests>` -> `0 passed; 7 failed` (observed now).
- Post-fix focused regression run: `cargo test -p goat2-host-cua --lib -- <7 tests>` -> `7 passed; 0 failed` in `0.83s` (observed now).
- Full CUA unit suite (post-R1 fixes, including 2 additional R1 regression tests): `RUST_TEST_THREADS=4 cargo test -p goat2-host-cua --lib` -> `617 passed; 0 failed; 7 ignored` (including `the_host_reads_its_own_responsible_process_on_macos`) (observed now).
- Full screen unit suite: `cargo test -p goat2-host-screen --lib` -> `251 passed; 0 failed` (observed now).
- Clippy: `cargo clippy -p goat2-host-cua -p goat2-host-screen --all-targets -- -D warnings` -> `exit 0` (observed now).
- Hygiene: `cargo fmt --check` (0 diffs), `python3 scripts/v1-lift.py --check` (`0 problems`), `python3 scripts/check-layers.py --manifests` (`0 violations`), `node scripts/check-discipline.ts origin/goat2` (`0 finding(s)`), `.dSYM` count = `0` (observed now).
- Local independent security review (Pure Neon): R1 `REQUEST_CHANGES` (3 P1 + 3 P2/P3 fixed locally) -> R2 `APPROVE` (0 remaining P0/P1 findings).
- `NOT RUN:` full workspace `cargo test --workspace`, live macOS Calculator end-to-end GUI run, Windows/Linux host test execution (Windows check runs in PR CI).

## Open Gaps
1. **Upstream `goat-si/goat-cu` `0.73.1-goat.7` (P0/P1)**:
   - `desktop_lease.rs:598-642,739-754`, `platform-macos/src/tools/click.rs:938,1030-1037,2441-3259`, `background_mutation.rs:43-45`: release `WorkerHold` / bound `BackgroundMutationLease` on watchdog timeout so a hung AX call cannot wedge `desktop-input.lock` in the first place.
   - `cua-driver-core/src/batch_tools.rs:2312-2318,3124-3150`: treat `args.get("target").is_some()` as targeted in `needs_lookup`, and avoid rewriting `press_key` into `type_text` when incompatible args like `duration_ms` are present.
