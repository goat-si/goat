# Desktop CUA Self-Healing (`DF-704`), Multi-Window `window_id` (`DF-201-R1`), Non-Bundled Diagnostic & `cliShim`

## Goal
Prevent permanent Desktop CUA lockouts after `session_ended`, stop silent cross-window `set_value` / `right_click` targeting when `element_token` is present, emit an honest `computer_use_driver_missing` diagnostic when `goat2-host` runs outside a `.app` bundle, and detect/report stale regular-file binaries in `~/.local/bin/{goat2,goat2-host,goat2-pen}` without clobbering running service hosts.

## Baseline & Audit Evidence
- Baseline: `13216bdf7a` (`origin/goat2`, 2026-12-07).
- Observed in code:
  - `crates/goat2-host-cua/src/cua/cursor_sync.rs:34`: fixed `"goat-host"` session label across all driver generations; no `SESSION_DEAD_CODES` classification or `session_dead` propagation.
  - `crates/goat2-host-cua/src/cua/refusal_routing.rs:426`: `"session_ended"` mapped to `RecoveryAction::Stop` instead of `RecoveryAction::Retry`.
  - `crates/goat2-host-cua/src/cua/engine.rs`: no `start_session` revival or drain-guarded driver recycle when `session_ended` is returned on a live transport.
  - `crates/goat2-host-cua/src/cua/desktop/input_plan.rs:500`: `if element_token.is_none()` omitted `window_id` on `set_value` and `right_click` whenever an element token was present, bypassing `cua-driver`'s cross-window check.
  - `crates/goat2-host-cua/src/cua/helper.rs:2659` & `crates/goat2-host-cua/src/cua/engine.rs:3521,4491`: `resolve_launch` discarded `diagnostic_reason` and returned generic `"This build has no computer use driver."` even when `enclosing_bundle(host_exe)` was `None`.
  - `apps/desktop/src/cliShim.ts`: did not exist on `origin/goat2`.

## Decisions
- `DF-704` 4-step recovery:
  1. Scope driver session labels per generation (`goat-host-<generation>`) in `cursor_sync.rs`, `engine.rs`, and `driver.rs` (`EmbeddedDaemon` `DaemonRequest.session_id`).
  2. Define `SESSION_DEAD_CODES = ["session_ended", "session_not_started", "session_unavailable"]`, strictly excluding `session_required`, `transport_lease_required`, and `session_revoked`.
  3. On dead-session refusal, first re-issue `start_session` (+ cursor sync) on the existing transport and retry pre-dispatch calls once; only recycle the cached driver if revival fails AND `has_other_thread_in_flight(current_thread)` is false (otherwise defer via `session_recycle_pending` until drained).
  4. Route `session_ended` / `session_not_started` / `session_unavailable` to `RecoveryAction::Retry` in `refusal_routing.rs` while keeping `session_revoked` as Tier 1 `HardBlock` / `Stop`.
- `DF-201-R1`: unconditionally forward `window_id: bound.window_id` on `set_value` and `right_click` even when `element_token` is present.
- Non-bundled diagnostic + `DF-703`: emit an outside-app-bundle diagnostic in `helper.rs` and `engine.rs` (`missing_driver_error`) while keeping `AppError.message()` static (`&'static str`, zero local path leakage) and tightening the legacy `GOAT2_FORCE_MANAGED_HELPER_COPY` opt-in branch.
- `C-REPL` `cliShim`: add `apps/desktop/src/cliShim.ts` + `apps/desktop/src/cliShim.test.ts` and wire read-only packaged startup inspection into `apps/desktop/src/main.ts` so stale regular-file binaries and running service hosts are never clobbered and version mismatches are logged clearly.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_cua_selfheal_windowid` | Neon Hotfix Lane 3 | `DF-704` + `DF-201-R1` + non-bundled diagnostic + `C-REPL` `cliShim` | `f7ae0e5c997d31691237e10ffd36f9a5ae81a316` (2026-12-07) |

## Verification Proofs
- Red-first failures observed prior to production fixes:
  - `set_value_and_right_click_always_forward_window_id_with_element_token` failed (`window_id` was `None`, expected `Some(7002)`).
  - `session_ended_routes_to_retry_not_stop_while_session_revoked_stays_stop` failed (`Stop` != `Retry`).
  - `non_bundled_host_exe_reports_honest_outside_app_bundle_diagnostic` failed (missing outside-app-bundle explanation).
  - `df704_session_ended_revives_via_start_session_with_generation_scoped_label`, `df704_session_ended_recycles_driver_when_revival_fails_and_no_other_thread_in_flight`, and `df704_drain_guard_defers_driver_recycle_while_another_thread_is_in_flight` all failed before fix.
- Post-fix observed results:
  - `scripts/disk-preflight.sh` -> ok (kache 2.4.0 healthy).
  - `cargo fmt --check` -> ok.
  - `RUST_TEST_THREADS=4 cargo test -p goat2-host-cua` -> 597 passed, 0 failed, 7 ignored.
  - `cargo check --locked -p goat2-host --all-targets` -> pass (0 warnings).
  - `cargo clippy --locked -p goat2-host-cua --all-targets -- -D warnings` -> pass (0 warnings).
  - `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`.
  - `pnpm -r typecheck` -> pass across all 43 workspace projects.
  - `pnpm --filter @goat2/desktop test` -> 1045 passed, 0 failed, 1 skipped (including 4/4 `cliShim.test.ts`).
  - `pnpm check:ratchets` -> pass (19/19).
- `NOT RUN:`: live macOS GUI TextEdit 2-window e2e with signed helper, Windows/Linux cross-OS CUA runs, full workspace `cargo test --workspace`.

## Open Gaps
- Independent reviewer pass for risky CUA engine / refusal-routing changes before batch merge into `goat2`.
- Optional follow-up to surface `cliShim` version-mismatch diagnostics in the desktop UI banner/tray if desired (currently logged cleanly in `desktop.log`).
