# 2026-12-19: GOAT 2 user-facing guards default to off (opt-in)

- **Base**: `origin/goat2` `65516bca12`, then `ab2291cd87` merged in (brings #6466 `phone.openUrl`, `phone.clipboard` and the tiered protected-apps policy), then `b8edd23535` (#6693 `agent-iphone` v0.1.0-alpha.19, #6633 sidecar process tree) and `fix/6618-phone-pause-state-sync` `26ab44c139` (#6649)
- **Owner directive (2026-12-19)**: every user-facing safety, input and privacy-curtain guard in GOAT 2 starts off and is turned on by a person; turned on, it is enforced as before. Secret redaction, credential handoff (`handoff.create`, `fillSecret`/`fillLogin`), authentication, pairing, device trust and sandbox escape prevention are unchanged.
- **Class**: C4 (permissions and public settings contracts).

## What changed

| Guard | Before | After | Where |
|---|---|---|---|
| Computer use strict input guards (`cuaStrictInputGuards`) | on | off; `true` opts in | `crates/goat2-contracts/src/settings.rs`, `crates/goat2-host-cua/src/cua/engine/construct.rs`, `desktop/bound.rs`, `desktop/guards.rs`, `engine/launch.rs` (an unset per-window policy now reads as relaxed) |
| Android `FLAG_SECURE` privacy curtain (`phoneSecureScreenCurtain`, new) | always on | off in the host (`relax_flag_secure`) and the sidecar (`--allow-flag-secure`); `true` opts in | `crates/goat2-phone/src/guards/toggles.rs` (applied to every sidecar reply in `SidecarTransport`), `PhoneGuardToggles::serve_args` |
| Sensitive-app denylist (`blockSensitiveApps`) | contract said off, host and sidecar enforced it anyway | built-in Tier A list off in the host policy, the secondary-surface screen and the sidecar (`--allow-sensitive-apps`); `true` opts in | `DenylistPolicyGuard::gated_by`, `PhoneGuardToggles::serve_args`, `native_daemon_args.rs` |

The two phone choices live in Settings > Devices (`device/config.json`, `DeviceSettingsRequest::Configure`, `POST /api/device/configure`). `DeviceService` hands every change to the shared `agent-iphone` daemon (`follow_phone_guards`, at build) and to the phone engine (`attach_phone_guard_sink`, called from `crates/goat2-host-ports/src/phone_policy.rs`).

## What stays on

- Lock screen, unknown lock state, biometric and PIN keypad findings, password fields (`hasPasswordField`, `isSecure` elements, masked regions), `secure_field_requires_fill_secret`, `fillSecret`/`fillLogin`, taint and `taint_abort`, the host curtain (pause, emergency stop, protected steps), incoming-call and banner guards, secure overlays in the surface-leak screen.
- The known-foreground check: with the denylist off a mutation still needs a known foreground app (the gated `DenylistPolicyGuard` keeps `fail_closed_on_unknown`). The Home-escape path and the sidecar curtain read rely on it.

## How this composes with #6466's protected apps

#6466 split protected apps into an immutable Tier 0 floor (OS authentication, keychains, password managers, authenticators, OS wallets), a built-in Tier A list (banking, payments, brokerage and the apps it added, such as Alipay), and a per-person list of added and excluded apps. The adapter builds one `DenylistPolicyGuard` from that config and gates it with `gated_by(guard_toggles)`. The same guard is the default policy guard and the engine's secondary-surface denylist, so `phone.openUrl`, `phone.clipboard`, Recents, multi-window and the notification shade all see the same answer.

| `blockSensitiveApps` | Tier 0 | Built-in Tier A (incl. #6466 additions) | Apps the person added | Apps the person excluded |
|---|---|---|---|---|
| `false` (default) | denied | allowed | denied | allowed |
| `true` | denied | denied | denied | allowed (Tier 0 cannot be excluded) |

An app the person adds to their own protected list is an explicit per-app opt-in, so it stays denied while the global switch is off.
- Computer use: `open_file` secret-file and terminal-handler refusals, web app shim refusals and the `destructive: true` requirement for system chords (an agent sets it; no person prompt).
- `finalConfirm` (already off), `remoteLiveAccess` (already `control`), `memoryDreamRequireL1Approval` (memory integrity, not an input guard), physical phone control grants (device trust).

## FLAG_SECURE relaxation rule

`relax_flag_secure` rewrites an observation-shaped detail only when all of these hold: the platform names Android, `locked` is exactly `false`, the curtain flags are booleans, there is no password field, secure element (`isSecure`), malformed element list, masked region or top-level transient curtain (each flag absent, null or false), there is positive `FLAG_SECURE` evidence (`flag_secure_window`, `secure_surface_blackout` or `dex_window_secure_reflection` banners, or `s1WindowManagerFlagSecure`/`s1DexWindowSecure`/`s4BlackFrameWhileDisplayOn`/`flag_secure` signals, or `fired` labels S1/S4), and every other banner or `curtainSignals` value is a known shape (a false or null flag, a summary flag, the `FLAG_SECURE` package list, a `FLAG_SECURE` `reason`, the `nullRootRetries` counter). Anything else keeps the curtain. It then sets `secureScreenDetected` and `privacyCurtainActive` to false, drops the `FLAG_SECURE` banners and signals and adds `flagSecureWindow: true`.

The transport applies it only to confirmed (or verdict-less) receipts, and to a receipt's `detail` only while the receipt's own top-level security fields are clear; refusals keep their diagnostics.

The signal names come from the strings in the pinned `agent-iphone` v0.1.0-alpha.18 linux-x86_64 binary (SHA-256 `3e9e1b68...de77`); the exact JSON shape of `curtainSignals` is not documented, so unknown shapes fail closed.

## Sidecar switches

`agent-iphone` v0.1.0-alpha.19 (#6693) has `serve --allow-flag-secure`: on an unlocked Android device it does not raise its curtain for a visible `FLAG_SECURE` window alone, while lock screen, password fields, unreadable window dumps, screenshot withholding, `fillSecret` and taint stay enforced. `PhoneGuardToggles::serve_args` passes it while `phoneSecureScreenCurtain` is false and `--allow-sensitive-apps` while `blockSensitiveApps` is false; both are omitted when the person turns the guard on.

The sidecar reads both switches when it starts. `SidecarTransport::ensure_socket` and `NativeDaemon::ensure_running` remember the arguments a running sidecar got and restart it before the next request when the person's choice no longer matches, so turning a guard on reaches the sidecar at once. A reply that still carries `flagSecureAllowedByHost` while the curtain is on (a request already in flight on the old process) is refused as a transport error.

## Line budgets

Files over 600 lines that this change touches end up shorter than on the base. That meant moving the UDS envelopes to `sidecar/envelope.rs`, `build_serve_args` to `native_daemon_args.rs` and the `types.rs` unit tests to `types_tests.rs`, plus small blank-line removals in tests. After the merge with `ab2291cd87`, `adapter.rs` is under 600 lines with `Goat2PhoneConfig` kept inline. `goat2-host-core` production lines went down (the configure conversion moved to `DeviceConfigureInput::from_settings_request`).
