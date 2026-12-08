# R4 Linux computer use: honest refusal routing and fail-closed session preflight

## Goal

On Linux (X11, Wayland, Hyprland), the host answers every refusal the pinned driver raises with an
honest, typed result, and refuses a session that cannot run computer use (no display, no session bus)
before it starts a driver, matching what PR #4413 did for Windows.

## Baseline & audit evidence

Baseline: `origin/goat2` @ `c7fd8d8532c6` (2026-12-08). Driver pin: `crates/goat2-host-cua/src/cua/pin.rs`
(`GOAT_CU_COMMIT` `0c667f0b`, release `cua-driver-rs-v0.73.1-goat.6`); its Linux source was read from the
pinned goat-cu checkout, `rust/crates/platform-linux` and `rust/crates/cua-driver-core` (read from code).

Gaps found on the baseline:

1. **`effect: "none"` reads as "input started".** The pinned Linux driver marks refusals that sent
   nothing with `effect: "none"` (`tools/impl_.rs` `input_error_result` for `foreground_unavailable` /
   `foreground_timeout`, `element_bounds_unavailable`, `background_pointer_failed`, `close_window_failed`;
   `tools/set_value.rs` `set_value_unavailable` / `option_not_found`; `tools/click.rs`
   `stale_element_token`). The contract's `ActionEffect` has no `none`. The host treats any effect other
   than `refused` as started (`driver_outcome.rs` `driver_reply_evidence`), so these refusals reached the
   agent as a possibly committed `downstream_failure`, and `action_result_from_driver` read them as
   `Sent { Unverifiable }`. `foreground_timeout` is the exception: `input/action.rs`
   `spawn_blocking_bounded` raises it after a worker that may already have sent input, so it must stay
   unverifiable.
2. **Hyprland refusals hide their reason.** `tools/impl_.rs` `hyprland_input_result` rewrites every
   compositor refusal to `code: background_unavailable | foreground_unavailable` with the compositor code
   in `reason` (and `unavailable`, `session_locked`, `display_asleep` from
   `wayland/hyprland_input.rs` `explain_session_unavailable`). The host answered all of them as Tier 2
   "this window does not take background input", including a locked session (`session_locked`), an
   operator approval the compositor is waiting for (`permission_required`, `pending_operator_approval`;
   both Tier 1 security in the driver's own `recovery_hint.rs` `tier_for_code`), a busy input lane
   (`lane_busy`, `primary_target_busy`), a revoked plugin (`plugin_disabled`, `plugin_shutdown`,
   `generation_exhausted`) and a stale target (`desktop_changed`, `stale_target`, `target_changed`).
3. **Linux-only codes are untyped.** `uinput_unavailable`, `popup_keyboard_grab`, `wm_chord_unavailable`,
   `modified_pointer_unavailable`, `background_pointer_failed`, `target_occluded` and `stale_observation`
   fell to the generic `driver_refused`.
4. **Portal denials carry no code.** `wayland/portal_screenshot.rs` ("xdg-desktop-portal Screenshot denied" /
   "not granted") and `wayland/portal_screencast.rs` ("portal ScreenCast start was refused", "portal
   ScreenCast consent was not granted within") answer with prose only, so a denied portal read as a
   generic downstream failure instead of Tier 1 `portal_consent_required`.
5. **Headless readiness starts a driver first.** On Linux `status::serves()` is true, so
   `CuaAppEngine::readiness` starts the probe driver (up to `PROBE_TIMEOUT` 20 s) before the session
   preflight runs, and a blocking preflight became `computer_use_unavailable` with "Quit and reopen
   GOAT 2". The `evaluate_non_macos_readiness` preflight branch is unreachable on Linux.
6. Host codes `wayland_portal_denied`, `atspi_unavailable`, `no_compositor`, `no_display`,
   `display_unavailable` are not emitted by the pinned driver; they stay as forward-compatible mappings.

## Plan

- `driver_outcome.rs`: `normalize_driver_effect` maps an off-contract `effect: "none"` to `refused` only
  for codes the driver raises before any input (`foreground_unavailable`, `element_bounds_unavailable`,
  `stale_element_token`), and to `unverifiable` for every other code, keeping the driver's word in
  `driver_effect`. Applied where driver replies enter the host, before `mark_unverified`
  (`driver/calls.rs` `call_envelope`, `driver.rs` `reply_from_parts`).
- `desktop/driver_replies.rs`: `linux_effective_code` lifts a known Hyprland `reason` (and the
  `session_locked` / `compositor_dpms_off` predicates) out of `background_unavailable` /
  `foreground_unavailable`; `driver_refusal_code` returns it so tier, guidance and `refusalCode` follow
  the real cause. Typed routing: locked session -> Tier 1 `screen_locked`; compositor approval -> Tier 1
  `permission_required` (ask the person); busy lane -> `unavailable`/busy, retry; revoked plugin ->
  `unavailable`, different route; stale target -> `stale_reference`; display asleep and
  `client_*` -> Tier 2 background unavailable with specific guidance. Linux-only codes typed. Portal
  denial prose from the pinned driver -> Tier 1 `portal_consent_required` only when no code is present.
- `permissions.rs`: `evaluate_linux_preflight` sets a typed `blocking_code` (`no_display`,
  `display_unavailable`, `dbus_session_unavailable`, `xdg_runtime_dir_invalid`,
  `wayland_session_unsupported`, `wayland_backend_disabled`); pure `linux_session_gate` evaluates the
  session-level ones from an env list without spawning anything.
- `engine/mod.rs` readiness: on Linux, run the hydrated env gate before `resolve_probe`; a block returns a
  typed `NotReady` at once and starts no driver. A driver-dependent block (GNOME 50+, Wayland backend off)
  keeps its typed code through `StatusProbeResult`.
- Refusal tables (`refusal_routing.rs`, `action_outcome.rs`): new codes added to tiers, recovery, reasons.
- Bonus: Windows-only clippy diagnostics (`driver/daemon.rs` test override, `engine/construct.rs` test
  setter: `cfg(all(test, unix))` like their only callers; `provision.rs` lock file `.truncate(false)`, the
  default made explicit).

## Verification

Linux lane machine (x86_64-unknown-linux-gnu), on the final branch head:

- `cargo test -p goat2-host-cua --lib`: 614 passed, 0 failed, 7 ignored.
- New tests: `pinned_linux_driver_refusals_route_honestly` and
  `only_effect_none_proven_before_input_reads_as_refused` (desktop/driver_replies.rs),
  `linux_session_gate_refuses_headless_sessions_and_keeps_real_desktops` and
  `linux_preflight_names_the_driver_dependent_blocks` (permissions.rs),
  `linux_preflight_blocks_answer_with_their_typed_code` (engine/tests/readiness_redaction_tests.rs).
- Red before green: with `normalize_driver_effect` disabled the Linux fixture test fails
  (`foreground_unavailable` + `effect: "none"` read as `downstream_failure`) and the normalization test
  fails (`effect` stays `"none"`); with only `linux_lifted_code` disabled it fails on the locked Hyprland
  session (`unsupported` instead of Tier 1 `screen_locked`).
- `cargo clippy -p goat2-host-cua --tests --no-deps -- -D warnings`: exit 0.
- `cargo check --workspace --tests`: exit 0.
- `cargo fmt --all --check`: exit 0.
- `pnpm check:ratchets`: exit 0. `python3 scripts/check-layers.py --manifests`: ok, 0 violations.
  `node scripts/check-discipline.ts origin/goat2`: 0 findings.

NOT RUN: macOS and Windows compile/clippy (no such target on this machine; the Windows clippy fixes and
the `cfg(target_os = "linux")` readiness block are reasoned, not compiled there). NOT RUN: a live
X11/Wayland/Hyprland session against the pinned driver, and a live headless readiness call (the gate
is proven by the pure decision table and the readiness mapping test).

## Plan audit (Codex gpt-6.1-terra xhigh, read-only)

Two P1s, both taken:

1. A blanket `none` -> `refused` is unsafe: `option_not_found` follows the combo-opening click
   (platform-linux tools/set_value.rs), `close_window_failed` follows the close request (x11/mod.rs),
   `background_pointer_failed` follows a real pointer dispatch. Fixed with the allowlist above;
   `foreground_unavailable` qualifies because a stop after keys is rewrapped without the code
   (wayland/niri/keyboard.rs `outcome`, input/foreground.rs activation check before the body).
2. Lifting the reason only in `driver_refusal_code` is not enough: the classifier reads the raw code.
   Fixed in `classify_driver_error` (refused branch), with partial deliveries left partial.

Also taken: `uinput_unavailable` sits in `cause`; Hyprland `stale_geometry` arrives as `stale_observation`;
normalize before `mark_unverified`; the readiness gate reuses `evaluate_linux_preflight` so compositor
sockets, session precedence and XWayland behave as before; the guard's `Drop` impl is gated with its type.
New readiness codes map to `AppAvailabilityReason::DriverUnavailable` (the default arm), which is correct.

## Code review (Codex gpt-6.1-terra xhigh) on `fc29aa34e3`

No P0/P1. P2s:

- The readiness gate dropped a failed gate task and went on to start a driver; now a task that could
  not run answers `computer_use_unavailable` (fail closed), and the gate reads the environment with
  `vars_os` so a non-UTF-8 variable cannot panic it. Fixed.
- The gate refuses an X11/SSH environment without `DBUS_SESSION_BUS_ADDRESS` or a valid
  `XDG_RUNTIME_DIR`, and `systemctl --user` hydration is skipped when `DISPLAY` is already set (SSH X
  forwarding). Kept on purpose: the baseline preflight already blocks exactly these environments
  (`evaluate_linux_preflight`), only after starting a probe driver and with "Quit and reopen GOAT 2";
  the gate makes the same decision earlier and typed. Changing what counts as a usable session is
  out of scope.
