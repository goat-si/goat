# Part 6 close: phone.waitAuth, device shake, app.waitFor rebind

## Goal

Close the last two Part 6 unwired seams (`phone-command-wiring` 2 -> 0, `device-action-and-frame-parity` 1 -> 0)
and the open `app.waitFor` follow-up in `docs/backlog/P2.md`.

## Baseline & Audit Evidence

Base `origin/goat2` `fb44541de7`.

- Observed (read): `CommandEngine` handles `PhoneCommand::WaitAuth` only for in-process devices and drops the
  one-time resume token on the `act` path; `resume()` never clears a pending challenge
  (`crates/goat2-phone/src/engine.rs` `begin_wait_auth`, `resume`). Production phones run through the sidecar,
  which had no gate at all (`crates/goat2-phone/src/adapter.rs` `use_sidecar_for`).
- Observed (read): `DeviceActionInput::Shake` answered `unsupported` on both iOS and Android
  (`crates/goat2-host-device/src/device/actions.rs`, `actions_android.rs`), as in GOAT 1
  (`apps/server/src/device/DeviceActions.ts:306`, `:460` at `916b5ccc1b`). GOAT 1 has no `phone.waitAuth`.
- Observed (read): `app.waitFor` items 1-3 of the P2 row had already landed; item 4 (rebind after a driver
  restart) had not: `UnlockedWaitVia` failed the wait on any generation change.

## Decisions

- waitAuth gate lives in `Goat2PhoneAdapter` (`crates/goat2-phone/src/adapter_wait_auth.rs`): local devices use the
  engine's `WaitAuthController` (new `try_begin_wait_auth`, `withdraw_wait_auth`), sidecar devices an adapter-held
  one that refuses act, batch, paced swipes and live input with `wait_auth_pending`; a HID release stays allowed. A
  sidecar challenge past its own timeout is dropped on the next check. `WaitAuthController::withdraw` records the
  token as used.
- `phone.waitAuth(reason, { timeoutMs? })` (`crates/goat2-host-screen/src/screen/phone_engine_wait_auth.rs`): opens
  the handoff (`open_wait_auth`), arms a drop guard that withdraws it, then releases HID through `act` (an unknown
  release taints and fails). It keeps the token on the host and resumes only after the lock screen
  (`locked: true`) on two observations in a row and later the phone unlocked, with no secure screen and no curtain,
  on two in a row. A secure field on an unlocked phone is no evidence (review r1 P1: a dismissed password field
  read as an authentication). Timeout ends `wait_auth_timeout` (lock seen) or `wait_auth_unverified` (not seen);
  after the release every failure reports `effectStarted` (review r1 P1). Local challenges now expire after their
  own timeout like sidecar ones, so a call cancelled before its guard existed cannot block a phone forever (review
  r1 P1). Lifting a touch (TouchEnd, TouchCancel) stays allowed during a handoff. Needs readiness and mutation
  access; effecting. The person completes it on the phone; no device-panel step.
- Shake: iOS simulator `simctl spawn <udid> notifyutil -p com.apple.UIKit.SimulatorShake`; Android emulator
  accelerometer pulses over the emulator console, restoring the reading it had (pulses and restore run on their own task, so a
  cancelled caller cannot skip the restore); physical Android stays
  `unsupported`. Device tools panel gets a Shake button for simulators and emulators.
- app.waitFor item 4: rebind like v1 `boundRequest` (list the bound window on the new driver, adopt its
  generation, then re-check stop, lock and pause); a suspect transport still fails at once.

## Active Branches/SHAs

| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| goat2_part6_close_phone_device_seams_waitfor | Part 6 close lane | waitAuth, shake, waitFor rebind | see READY report (2026-12-09) |

## Verification Proofs

- Red-first: goat2-phone wait-auth tests do not build without the new adapter API; the prelude test fails on the
  old `prelude.js`; the shake vitest fails without the button; the waitFor rebind test fails on the old adapter
  (the wait stops after the generation bump).
- Review r1 (codex xai/grok-4.7): 0 P0, 3 P1 (all fixed with tests), 2 P2 (shake restore fixed; adapter scope
  recorded in Open Gaps), 1 P3 (stop/lock/pause re-check and test lock bound fixed).
- Results of `cargo test`, clippy, fmt, vitest, typecheck, ratchets and the audit are in the READY report.

NOT RUN: real iOS simulator or Android emulator shake and a real locked phone through `phone.waitAuth` (Linux lane
machine, no Xcode or emulator); macOS and Windows builds.

## Open Gaps

1. The device panel does not yet show a `screen.phone()` waitAuth handoff (it shows the physical-iOS
   `wait-auth` route only); the person sees the lock screen on the phone itself.
2. The sidecar handoff lives on one `Goat2PhoneAdapter`; another adapter on the same daemon (the device backend)
   does not see it (review r1 P2). An input already past the gate when the handoff opens still completes.
3. The waitFor rebind keeps v1's window check but does not evict per-target caches; a wait reads none of them,
   and clicks still fail `stale_reference` on the old generation (review r1 P3).
