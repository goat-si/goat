# Lane W1: Cross-OS CUA Refusal Guidance, App Availability Stability, and Chrome Relay Guidance

- **Scope:** GitHub issues `#8255`, `#8256`, `#8259` against `goat2` (`bccea66027`, rebased from `6d2304fbcf`).
- **Date:** 2027-01-01

## Root Causes & Decisions

1. **`#8255` (`background_unavailable` macOS playbook/text leaked on Windows & Linux):**
   - `crates/goat2-host-cua/src/cua/refusal_routing.rs` emitted `playbook: Some("multi-window-appkit")` and AppKit-only text (`file panel or sheet`, `parent window key`, `Window menu`, `AXTextArea/AXTextField`) on every OS.
   - Extracted `pass_through_guidance_for_os(code, os)` with explicit `macos`, `windows`, and `linux` branches for `background_unavailable`, gated `multi-window-appkit` and macOS-only phrasing (`Window menu`, `AX element`, `AXTextArea/AXTextField`) on `os == "macos"` across all Tier 2 arms (and `verified_type_text_refusal_reply` in `crates/goat2-host-cua/src/cua/engine/input_reply.rs`).

2. **`#8256` (Intermittent `availability.app` `computer_use_permission_pending` / `helper_unavailable` during active sessions on Windows & macOS):**
   - `CuaAppEngine::availability_snapshot()` calls `readiness_waiting(ProbeWait::Peek)`. After `READY_FOR` (10 s) expired, `cached_readiness()` returned `None`, causing `Peek` to spawn a background probe in `ProbeSlot` with `Duration::ZERO` wait and immediately report `computer_use_permission_pending` (`available: false`). On the next cell, `Peek` consumed the late `ProbeSlot::Finished` result (`available: true`, resetting the slot to `Idle`), but `app_engine.rs` only wrote `self.ready` when `wait == ProbeWait::Full` — causing consecutive cells to alternate `false -> true -> false -> true`.
   - Fix: `ProbeSlot` (`crates/goat2-host-cua/src/cua/status/bounded.rs`) captures the conservative monotonic `sampled_at: std::time::Instant` when a probe **starts** (before OS reads/shutdown) and returns it via `Bounded::Ready` / `Bounded::TimedOut` -> `StatusProbeResult::sampled_at`, paired with a strictly monotonic `preflight_seq` allocated right before the OS platform preflight check (`status.rs`). `CuaAppEngine` tracks explicit invalidations and independent monotonic watermarks (`ReadinessInvalidation { epoch, at, latest_driver_at, latest_preflight_seq, commit_seq }`) across all invalidation paths (`callbacks.rs`, `activity_stop.rs`, `stop.rs`, `launch.rs`, `settings_overlay.rs`, `linux_session.rs`). While a background refresh is pending on `Peek` with no live preflight blocker, verified `AppReadiness::Ready` (with matching live Linux display on Linux, and never while stop-fenced) is preserved instead of flapping to pending; cold starts, explicit invalidations, live preflight blockers, and prior `NotReady` stay pending (preventing stale Settings errors, `#5726`). Completed probes refresh `self.ready` with their conservative `sampled_at` (never resurrecting pre-invalidation results, never accepting expired `Ready`, and never stretching `Full`'s 10 s `READY_FOR` revocation bound).

3. **`#8259` (`screen.listTabs({ engine: "chrome" })` misleading "open the GOAT desktop app" nextStep when GOAT Desktop is already open):**
   - Checked open PRs `#8231` and `#8244` on origin to avoid duplicating or conflicting with `chrome_family.rs` / `installer.rs`.
   - Added `TabPort::desktop_attached(&self) -> bool` (`crates/goat2-host-screen/src/screen/relay.rs`, `headless_browser/fallback.rs`, `engines/port/tab_port.rs`).
   - Added engine- and attachment-aware `unavailable_message`, `unavailable_step`, and `unavailable_from_for` in `crates/goat2-host-screen/src/screen/tabs/args.rs`, wired through both `send_list_tabs_bounded` and `send_and_unwrap_with_upload_roots` in `crates/goat2-host-screen/src/screen/tabs/relay_send.rs`.
   - Aligned `refusal_step("extension_not_connected")` with `#8231` (no mandatory `--extension-id <id>`) and `#8244` (`The requested browser profile is not connected to GOAT.`), adding `engine: "builtin"` and `screen.app()` fallback guidance. Never suggests opening the GOAT desktop app when GOAT Desktop is already connected or an external engine (`chrome`/`aside`/`ego`) was requested.

## A-Gate Plan Audit

Independent A-Gate audit flagged 5 P1 items, all resolved before implementation:
1. Store monotonic `completed_at: std::time::Instant` directly in `ProbeSlot` instead of `checked_sub(age).unwrap_or_else(Instant::now)` so `READY_FOR` can never be stretched on underflow/paused clocks.
2. Track `ReadinessInvalidation { epoch, at }` across all invalidation sites so pre-invalidation `ProbeSlot` late results cannot resurrect cleared readiness.
3. Preserve only `AppReadiness::Ready` on `Peek` + `check_pending` (never `NotReady`) so Settings `#5726` never attaches stale permission errors to a freshly `Ready` reply.
4. Thread `desktop_attached` and `requested_engine` through both `send_list_tabs_bounded` and `TabSend::Unavailable` (`unavailable_from_for`), not just `send_and_unwrap_with_upload_roots`.
5. Switch `window_not_key` from `cfg!` to runtime `os == "macos"`, and OS-gate `not_editable`, `stage_manager_thumbnail`, and the `_ =>` wildcard arm in `refusal_routing.rs`.

## Review R1 (Codex `gpt-6.1-terra` xhigh on `da07bea7a0`)

Review R1 flagged 3 P1 readiness ordering/timestamp issues and 1 P2 cross-OS wording issue, all resolved:
1. **P1 #1 (in-flight probe spanning invalidation & Full check):** `ProbeSlot` now captures conservative `sampled_at: std::time::Instant` when a probe **starts** (before OS reads/shutdown) and passes `(sampled_at, value)` through the `watch::channel`. Both `Peek` and `Full` validate `sampled_at >= inv.at` and `inv.epoch == start_epoch` before any state mutation (`grants_missing`, `confirm_driver_recovery`, `helper_escape_tap`, `linux_session`, `self.ready`); `Full` retries once cleanly on `PreInvalidation`.
2. **P1 #2 (delayed shutdown / competing waiters):** `sampled_at` is captured at probe start and transmitted directly through `watch::channel` — never synthesized as `Instant::now()` on delivery — so slow `driver.shutdown()` or slot replacement can never stretch `READY_FOR`. Added unit test in `crates/goat2-host-cua/src/cua/status/bounded.rs`.
3. **P1 #3 (out-of-order completion/processing):** `ReadinessInvalidation` tracks `latest_sample_at`; `commit_probe_sample` / `commit_linux_probe_sample` reject any older sample (`sampled_at < latest_sample_at` or `< cached.at`) as `Superseded` before state mutations and return the newer cached readiness.
4. **P2 (`panel_key_not_bound` & `stage_manager_thumbnail`):** OS-gated `reason`, `next_step`, and `playbook` on `os == "macos"` and expanded `os_guidance_tests` to check `reason`, `next_step`, and `playbook`.

## Review R2 (Codex `gpt-6.1-terra` xhigh on `abd53069ad`)

Review R2 flagged 3 subtle readiness concurrency edge cases, all resolved:
1. **Atomic cache + grant/escape-tap commit:** `grants_missing` and `helper_escape_tap` / `escape_tap_available` updates now run inside `apply_probe_side_effects_locked` under the same `ready` -> `ready_invalidation` critical section before releasing the lock, and `confirm_driver_recovery().await` checks `commit_seq` so an older/invalidated sample never interleaves or clears a newer state.
2. **Per-waiter preflight total ordering:** `status::read_waiting` allocates a strictly monotonic `preflight_seq` immediately before running `probe_platform_preflight_with_status`, and `ReadinessInvalidation::latest_sample` orders complete observations by `(sampled_at, preflight_seq)` (`order <= prev` rejected as `Superseded`).
3. **Timed-out probe start timestamp:** `Bounded::TimedOut` now carries `sampled_at` (the hung probe's start instant) into `StatusProbeResult::sampled_at`, so a `Full` waiter joining a pre-invalidation hung probe rejects it as `PreInvalidation` without clearing `grants_missing` or skipping its post-invalidation retry.

## Review R3 (Codex `gpt-6.1-terra` xhigh on `945ceaa88e`)

Review R3 flagged 4 P1 blockers and 1 P2 test flake, all resolved:
1. **Atomic stop-fence recovery (`confirm_driver_recovery_if_commit`):** Moved the `commit_seq` re-check inside `inner -> ready -> ready_invalidation` in `crates/goat2-host-cua/src/cua/engine/stop.rs` so no concurrent unconfirmed stop or newer readiness commit can interleave before clearing the stop fence.
2. **Freshness-filtered `Superseded`:** `commit_probe_sample` and `commit_linux_probe_sample` filter cached readiness by `at.elapsed() < READY_FOR` (and live display on Linux) before returning `Superseded(Some(_))`, and `Full` retries once on `Superseded(None)` instead of ever returning an expired `Ready`.
3. **Cross-OS vs Linux-scoped test gating:** Split cross-platform unit tests (`readiness_commit_guards_invalidation_ordering_expiry_and_recovery`, `#[cfg(test)]`) from the Linux fake-driver integration test (`availability_snapshot_preserves_verified_ready_and_guards_invalidation`, `#[cfg(target_os = "linux")]`) so macOS CI does not run a Linux-shaped `responsible_pid == pid` fake driver.
4. **Never clear `grants_missing` on `HelperUnreachable`:** `grants_missing_for_readiness` returns `None` for `ComputerUseReadiness::HelperUnreachable` so an unreachable helper never clears a verified missing-grant state.
5. **Deterministic waiter join (P2):** Replaced spawned-waiter races and 50 ms sleep in `bounded.rs` and `app_engine.rs` with pinned `tokio::select! { biased; ... }` synchronization before releasing the probe gate.

## Review R4 (Codex `gpt-6.1-terra` xhigh on `19ee775349`)

Review R4 verified all R3 fixes and flagged 1 remaining P1 freshness check on `Accepted`:
1. **Expired `Ready` rejection (`ProbeSampleCommit::Expired`):** Both `commit_probe_sample` (`app_engine.rs`) and `commit_linux_probe_sample` (`linux_session.rs`) now reject any `AppReadiness::Ready` sample with `sampled_at.elapsed() >= READY_FOR` before mutating cache, `grants_missing`, escape tap, Linux session, or stop-fence recovery; `Full` retries once on `Expired` and fails closed otherwise. Added cross-platform regression coverage in `readiness_commit_guards_invalidation_ordering_expiry_and_recovery`.

## Review R5 (Codex `gpt-6.1-terra` xhigh on `c2ec54c48b`)

Review R5 verified the R4 commit-point expiry guard and flagged 1 remaining post-commit await window during stop-fence recovery:
1. **Freshness + commit-sequence return on stop-fence recovery:** `stop.rs::confirm_driver_recovery_if_commit(expected_commit_seq, sampled_at) -> bool` now re-checks both `inv.commit_seq == expected_commit_seq` and `sampled_at.elapsed() < READY_FOR` atomically under `inner -> ready -> ready_invalidation`, returning `false` if expired, superseded/invalidated, or unconfirmed stops remain alive. `readiness_waiting` retries once for `Full` (and fails closed otherwise) whenever recovery returns `false`. Added deterministic held-`inner` regression in `stop.rs` and direct `commit_linux_probe_sample` expiry check in `app_engine.rs`.

## Review R6 (Codex `gpt-6.1-terra` xhigh on `64ed2eff23`)

Review R6 verified R5's `confirm_driver_recovery_if_commit` and Linux `Expired` test with zero other findings, and flagged 1 remaining cache shortcut while stop-fenced:
1. **Do not cache or serve `Ready` while stop-fenced:** `commit_probe_sample`, `commit_linux_probe_sample`, `cached_readiness`, `has_verified_ready`, and `Superseded` all refuse to cache or serve `AppReadiness::Ready` while `self.is_stop_fenced()` is true (and `confirm_driver_recovery_if_commit` clears `self.ready` if alive unconfirmed stops remain), preventing fenced `Full` retries or concurrent callers from bypassing recovery via cached/superseded `Ready`. Added end-to-end held-`inner` `readiness_waiting` tests for both `Full` retry and `Peek` fail-closed plus concurrent `cached_readiness().is_none()` checks.

## Review R7 (Codex `gpt-6.1-terra` xhigh on `da883f54a4`)

Review R7 confirmed zero P0/P2/P3 findings and flagged 2 remaining P1 fence edge cases, both resolved:
1. **Fenced helper `PermissionMissing` fail-closed:** Extracted `should_confirm_recovery_for_ready(&committed, &answer.state, is_fenced)` so when a helper `PermissionMissing` maps to `AppReadiness::Ready` while `is_stop_fenced()` is true, `readiness_waiting` fails closed with `driver_stop_unconfirmed` instead of skipping recovery and returning `Ready`.
2. **Synchronized fence checks inside `ready` lock:** Moved every `self.is_stop_fenced()` check inside the `self.ready` lock (`cached_readiness`, `has_verified_ready`, `Superseded`, `commit_probe_sample`, `commit_linux_probe_sample`), re-checking `self.is_stop_fenced()` after writing `*cached` (clearing `*cached = None` and reporting `fenced: true` if a concurrent cancel-safe shutdown installed the fence) and checking `fenced || self.is_stop_fenced()` before returning `Ready`. Added unit coverage for fenced helper `PermissionMissing` and a blocked-on-`ready` concurrent fence installation interleaving in `stop.rs`.

## Review R8 (Codex `gpt-6.1-terra` xhigh on `a4475968fb`)

Review R8 flagged 1 P1 ordering edge case between independent driver and platform-preflight observations plus 2 helpful P2 polish items, all resolved:
1. **Independent driver vs platform-preflight ordering (`is_sample_superseded` + `record_sample_watermarks`):** Split `ReadinessInvalidation` into independent `latest_driver_at: Option<Instant>` and `latest_preflight_seq: Option<u64>` watermarks so a strictly newer blocking platform preflight (`preflight_seq > latest_preflight_seq`, e.g. UAC/secure desktop) supersedes a cached `Ready` even when its driver probe started earlier, while `Ready` still requires BOTH observations to be at least as fresh (`sampled_at >= latest_driver_at && preflight_seq > latest_preflight_seq`). Added deterministic two-probe regression in `app_engine.rs`.
2. **Pending `Peek` live preflight guard (P2):** `Peek + check_pending` no longer preserves verified `Ready` if the live platform preflight already detected `preflight_block` or `secure_desktop`.
3. **Bound external tab engine propagation (P2):** Added `TabPort::tab_engine` (implemented on `RoutingTabPort`) and resolved bound tab engines in `relay_send.rs` so `Unavailable` on existing Chrome/Aside tabs never advises opening GOAT Desktop.

## Review R9 (Codex `gpt-6.1-terra` xhigh on `280a92dcd6`)

Review R9 verified the R8 independent watermarks and bound-tab engine routing, and flagged 1 remaining pending-probe preflight watermark gap + 1 devlog wording drift:
1. **Atomic pending blocking preflight recording (`record_blocking_pending_preflight`):** When `probed.check_pending` sees `probed.preflight_block.is_some() || probed.secure_desktop`, `readiness_waiting` now records `probed.preflight_seq` atomically under `ready -> ready_invalidation` (and `linux_session` first on Linux), advancing `latest_preflight_seq` and `commit_seq` and clearing cached `Ready` (and blocking `linux_session` for Linux blocking codes) so delayed older healthy preflights cannot commit `Ready` or clear a stop fence and subsequent pending `Peek`s cannot return previously verified `Ready`. Added cross-platform interleaving regression in `stop.rs`.
2. **Devlog wording (P2):** Updated section 2 to reflect `sampled_at` captured at probe start rather than `completed_at`.

## Verification

- Red-first regression proofs failed on `6d2304fbcf` before fixes and pass after fixes:
  - `#8255`: `cua::refusal_routing::os_guidance_tests::pass_through_guidance_splits_macos_windows_and_linux_cleanly`.
  - `#8256`: `cua::engine::app_engine::availability_snapshot_tests::{readiness_commit_guards_invalidation_ordering_expiry_and_recovery, availability_snapshot_preserves_verified_ready_and_guards_invalidation}` and `cua::status::bounded::sampled_at_preserves_start_instant`.
  - `#8259`: `screen::tabs::relay_send::chrome_list_tabs_unavailable_when_desktop_attached_never_says_open_goat_desktop_app` and `screen::tabs::args::install_note_tests`.
- Targeted tests: `goat2-host-cua` (27/27 passed), `goat2-host-screen` (42/42 passed).
- `cargo clippy --locked -p goat2-host-screen -p goat2-host-cua --all-targets -- -D warnings`: pass (0 warnings).
- `cargo fmt --check`: pass.
- `node scripts/check-discipline.ts origin/goat2 HEAD`: 0 findings.
- `node scripts/check-ratchets.ts`: pass.
- NOT RUN: full workspace `cargo test --workspace` / repo-wide `vp check` / `vp run -r test` (scoped CI mode), live Windows 11 / macOS host smoke runs (verified via pure cross-OS dispatch tests and real Linux fake-driver tests; Windows/macOS CI & host verification deferred to PR CI / Stage 2).
