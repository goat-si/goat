//! First-class built-in `phone-use` skill (`PG-01..PG-04`).
//!
//! Covers `screen.phone()` inside `goat_screen_run` across physical iPhone (USB/Wi-Fi),
//! iOS Simulator, and Android / foldable multi-display targets via the `agent-iphone` pure-Rust
//! engine. Contains zero currency-sigil characters so downstream skill parsers never misread
//! skill prose as skill mentions.

use std::path::Path;

pub use crate::skills::builtin::PHONE_USE_SKILL_CORE;

/// Embedded reference: `references/phone.md` (`PhoneUseGuide` recipes & recovery playbooks).
pub const PHONE_USE_REFERENCE_MD: &str = include_str!("references/phone.md");

/// Full `phone-use/SKILL.md` written to `<dataDir>/builtin-skills/phone-use/SKILL.md` and
/// loadable on demand via built-in skill resolution. Its `<phone_use>` block repeats
/// [PHONE_USE_SKILL_CORE] verbatim (asserted in tests).
pub const PHONE_USE_SKILL_MD: &str = r#"---
name: phone-use
description: Operate physical iPhone (USB/Wi-Fi), iOS Simulator, and Android / foldable devices via screen.phone() in goat_screen_run.
---

<phone_use>
iPhone/iPad, iOS Simulator, Android emulator/device: drive all UI via `device.open` + `screen.phone()` in `goat_screen_run`, never raw `adb shell input/screencap/uiautomator` or `xcrun simctl io/ui`; those CLIs only for install, `adb reverse`, logcat, boot/shutdown, or a reported fallback after `screen.phone()` fails. `phone.claimControl()` (0 args) before input; `phone.type(target, text)` is target-first; re-observe after `taint_abort`; secrets only via `phone.fillSecret`.
</phone_use>

## Phone Use first (iPhone, iOS Simulator, Android emulator or device)
- **Always** drive a physical iPhone/iPad, an iOS Simulator, or an Android emulator or physical Android device through GOAT Phone Use: `device.list` / `device.open` (via `goat_call`) to find and open it, then `screen.phone()` inside `goat_screen_run` for every UI step: observing, screenshots, taps, swipes, text and Korean/CJK input, hardware buttons, and launching apps.
- **Never** script the UI with raw `adb shell input`, `adb shell screencap`, `adb shell uiautomator`, `xcrun simctl io` or `xcrun simctl ui` when `screen.phone()` covers the step.
- **`adb` / `xcrun simctl` are for non-UI plumbing only**: building and installing the APK or app, `adb reverse`, `logcat` and device logs, `simctl boot` / `erase` / `shutdown`. Use them for UI only as a fallback after `screen.phone()` refused or failed, say so in your report with the refusal code, and file or fix the Phone Use bug instead of silently working around it.

## Canonical Turn-1 Cheat Sheet (copy-paste shapes & arg-order traps)
```js
const phone = await screen.phone();                  // or screen.phone({ deviceId })
const info = await phone.describe();                 // geometry, orientation, lock/control state
await phone.claimControl();                          // 0 args! required before mutations
const obs = await phone.observe({ screenshot: true }); // snapshotId + elements + obs.ref(n)
screen.emitImage(obs);                               // keep >1 screenshot in one cell (or return them)
await phone.tap(obs.ref(4));                         // "@e4" | { ref: "@e4" } | obs.ref(4) | { x, y }
await phone.type(obs.ref(5), "서울 날씨");           // TRAP: phone.type(target, text) is TARGET-FIRST!
await phone.swipe({ x: 200, y: 780 }, { x: 200, y: 360 }, { durationMs: 250, motion: "flick", edge: "bottom" });
await phone.press("home");                           // "home" | "lock" | "volume_up" | "volume_down" | "back"
await phone.openApp("com.apple.Preferences");        // launch/activate by bundle/package ID
await phone.pressKey("enter");                       // keyboard key ("enter" | "delete" | "tab") or iOS key chord ("cmd+a", "cmd+c") when keyChords is advertised; press() is hardware
await phone.waitFor("Sign in", { timeoutMs: 5000 }); // polls observe until shown -> { refId, snapshotId }; sends nothing
await phone.waitGone("Loading");                     // until gone from a complete, unlocked, uncurtained screen
await phone.waitStable();                            // until the screen stops changing ({ stableMs?, timeoutMs? })
await phone.fillSecret(secretHandle, "text", obs.ref(3)); // mode "keypad" | "ax_press" | "text"; target = the secure field (never echoes)
await phone.releaseControl();                        // 0 args; emergency halt: await phone.emergencyStop()
// Arg-order traps: tab.type(text, target) & app.type(text, target) vs phone.type(target, text) vs setValue/select/upload(target, val)
```

See references/phone.md for PhoneUseGuide recipes, all 13 phone refusal codes, Korean/CJK IME readback, and failure recovery playbooks.
See references/errors.md for screen error codes, receipts, and recovery.
See references/workflows.md for shared screen-code workflows.

## Fast mobile dev loop (avoid rebuild loops)
A UI tweak should reach the screen in seconds. Before any build, name the layer the edit changed: only native code, native dependencies, config plugins, app config, entitlements or the manifest need a native build.
- **React Native / Expo**: build and install a Debug dev client once per native fingerprint (`npx expo-updates fingerprint:generate --platform ios`, or `android`), keep Metro running (`npx expo start --dev-client`) and let Fast Refresh apply JS/TS/TSX edits in about a second. Never re-run `expo prebuild --clean`, `expo run:ios`, `xcodebuild` or `gradlew assembleRelease` for a JS/TSX edit.
- **Native iOS (SwiftUI / UIKit)**: incremental Debug `xcodebuild` with one persistent `-derivedDataPath` (after an edit `build-for-testing` again before `test-without-building`, which reruns the last binary); snapshot tests (swift-snapshot-testing) or hot reload (InjectionIII, HotReloadKit) when the project already has them. Never delete DerivedData or switch to a clean or Release build for a UI tweak.
- **Native Android (Kotlin / Jetpack Compose)**: incremental `./gradlew installDebug --build-cache`, or headless JVM screenshot tests (Roborazzi, Paparazzi) that render PNGs in seconds without an emulator when the project has them. Never `gradlew clean` for a UI tweak.
- **Flutter**: keep one `flutter run` session alive and hot reload it: `r` in a terminal; without one, start it with `--pid-file <file>` and send SIGUSR1 (`pkill -USR1 -F <file>`; SIGUSR2 hot restarts), or use `app.restart` with `fullRestart: false` over `flutter run --machine`. Restart the session only for native or plugin changes.
- **Verify on the open device**: `device.open` once and keep it open while iterating; install with `simctl install` / `adb install -r`, launch with `phone.openApp(bundleId)`, and after each reload `phone.waitStable()`, then `phone.observe({ screenshot: true })`. When an edit does not show, check the Metro or Flutter log reached the app before rebuilding.
- **Rebuild circuit breaker**: at most one build per unchanged native layer. When a build, install, Metro or pairing step fails, read its log and fix the named cause before running it again; the same failure twice with nothing changed means stop and report the log lines, never a third identical run. A connection error from Metro or the dev server is not a reason to rebuild. Keep clean and Release builds for a named cache fault, native or dependency changes, and one final verification pass.

See references/phone.md section 5 for the edit-to-reload table and per-platform commands.

## Surface & control boundaries
- **Surface**: `await screen.phone()` (or `await screen.phone(deviceId)` / `await screen.phone({ deviceId })`) inside `goat_screen_run` drives physical iPhone over USB/Wi-Fi, iOS Simulator, and Android / foldable multi-display targets through GOAT's pure-Rust `agent-iphone` engine.
- **Defaults**: device support and agent device access are on by default, so simulators and emulators are ready at once (a person can turn either off in Settings -> Devices). Physical iPhones and Android phones stay read-only until the person enables control for that phone. Call `await phone.claimControl()` with **ZERO arguments** before mutating input — never pass guest `preempt` or `owner` options (refused unsent; operator-only leases are host-managed).
- **Arg-order trap**: `await phone.type(target, text)` takes the target FIRST and text SECOND — the exact opposite of `tab.type(text, target)` and `app.type(text, target)`. `target` must be an `@eN` ref, `{ ref, snapshotId? }`, or `obs.ref(n)` handle (never `{ x, y }`).
- **Another machine's phone**: `await screen.phone({ host: "<machine name or id>", deviceId? })` binds a simulator or emulator on a trusted Pen 2 machine of this fleet; every later call of that `phone` runs there (`result.host` names it). That machine decides: its Remote access for Devices (`off` refuses with `live_access_off`, `view` allows describe/observe/waits only with `live_access_view_only`, `control` allows input), its own agent device access, pauses and emergency stop. Without `deviceId` it picks a booted simulator or emulator. Physical phones there are refused (`remote_physical_phone_refused`) unless that machine's owner allowed remote agents on them. `phone.fillSecret` and `phone.waitAuth` never run across machines (`secret_fill_remote_refused`, `remote_phone_unsupported`): secrets stay on this machine. A lost answer after input is `unknown_outcome` (taint_abort): observe before acting again.
- **Fail-closed guards**: privacy curtain (`privacy_curtain_active` / `secure_screen_active`), lock screen (`locked: true` / `wait_auth_pending`), incoming or active call (`incoming_call_active` / `active_call_in_progress`), top notification banner (`banner_guard`), operator-only controls (`operator_only`: only the operator may stop/resume), and secure fields (`AXSecureTextField` on iOS, `FLAG_SECURE` on Android) fail closed. Never attempt to bypass Face ID, Touch ID, passcodes, or CAPTCHAs.
- **Driver refusals & diagnostics (`nothingSent: true`)**: `input_injector_busy` / `driver_not_sent` (receipts may include `driverDiagnostics`) means nothing was sent — wait briefly, `phone.observe()`, and retry; `input_injector_unavailable` means Android/device input injection is unavailable (check OEM/DEX settings and stop); `ax_timeout` on observe is retryable (`nothingSent: true`); `target_obscured_by_ime` means the on-screen keyboard covers the target (dismiss the keyboard or scroll, then re-observe).
- **Uncatchable `taint_abort` & readback honesty**: after any `unverifiable` or `Effect::Unknown` (`unknown_action_effect` / `unknown_outcome`) phone mutation, the host aborts the cell with `abortReason: "taint_abort"` (piercing `try / catch`), and subsequent mutations fail with `tainted_session` until a fresh `await phone.observe()` clears taint. Never blindly resend taps or text.
- **Secrets**: fill agreed credentials only with `await phone.fillSecret(handle, mode?, target?)` (`"keypad"` | `"ax_press"` | `"text"`); `target` is the secure field or keypad from the current observation (`obs.ref(n)`, `"@eN"` or `{ ref }`). A text fill on an unlocked screen needs it (`secure_target_required`); a target that is not a password field is refused (`target_not_secure_field`), and so is a keypad fill off the keypad (`keypad_target_required`); each refusal sent nothing, so observe and pass the right target. Plaintext is never echoed in return values, observations, logs, or chat.

## Practical recipes
- **Multiple screenshots in one cell**: when one cell calls `phone.observe({ screenshot: true })` several times without naming them, GOAT attaches **only the latest capture** by default and reports the omitted count in `screenshotsDropped` / `droppedImageRefs` / `screenshotHint` (incomplete cells and secret-fill cells attach none unless named). To keep every screenshot in one cell (within the cell's 2 MiB `imageBytes` budget), call `screen.emitImage(obs)` for each capture or return them / their `imageRef`s (`return { obs1, obs2 }`).
- **Reading an observation** (iOS and Android alike): `obs.elements[i]` is `{ elementRef: { refId: "@e<i+1>", snapshotId }, label, value, role, bounds: { x, y, width, height }, enabled, isSecure }` (there is no `el.ref` or `el.refId`); its handle is `obs.ref(i + 1)` or `obs.ref(el.elementRef.refId)`. A new `phone.observe()` retires the previous `obs`: its handles then fail `stale_reference`.
- **Offscreen rows**: lists report rows scrolled out of view; tap only elements with `bounds.height > 0` whose bounds lie on the screen, and swipe to bring others in.
- **After a transition** (a tap that opens a screen, `openApp`, `press("back")`): `await phone.waitStable()` before observing (defaults `stableMs: 250, timeoutMs: 5000`). It compares whole observations, so where one `observe()` takes 1.5 to 2.4 s (iOS) give it at least three of them (`waitStable({ timeoutMs: 8000 })`) or just `observe()` again; a 3 s timeout there ends `wait_timeout`. A blank, loading or video-only screen has no elements to compare and never settles (`wait_timeout` with `elementlessPolls`): take `observe({ screenshot: true })` instead. On Android `press("back")` first closes a shown keyboard; with no keyboard it goes back one screen and can leave the app.
- **After `openApp()`, `observe()` before `swipe()` or a `{ x, y }` tap**: the first gesture after an app switch with no `observe()` between is refused `policy_denied` (`foreground_changed`: foreground app changed since the last observation) and sends nothing. Observe, then swipe or tap.
- **Switch / toggle rows**: on a full-width Settings or preference row a tap on the row's centre (its label) can do nothing. Tap the switch itself: its own `@eN` ref when the observation lists one, else a `{ x, y }` point on the trailing knob near the row's right edge (row `bounds.x + bounds.width - 40`, vertical centre). Then `observe()` and check the switch's `value` flipped before moving on.
- **Safari / WebKit fields (iOS)**: typing into a web `<input>` often reads back unverifiable and ends the cell with `taint_abort`. Type one field per cell; the next cell's `observe()` clears the taint and shows the text; dismiss the keyboard by tapping its checkmark (Done) from that observation.
- **Long press**: `phone.swipe({ x, y }, { x: x + 2, y }, { durationMs: 750 })` holds 750 ms with a 2 pt move.
- **First call is slower**: the `agent-iphone` sidecar is installed or upgraded (its `.verified-manifest.json` checked) on the first `screen.phone()` of a session, not on `device.open`.
- **Keyboard key chords (`keyChords`)**: `await phone.pressKey(...)` supports modifier key chords (for example `"cmd+a"`, `"cmd+c"`) on iOS Simulator / iOS when the sidecar advertises `keyChords` (`v0.1.0-alpha.19+`); older sidecars refuse with `unsupported_key_chord` (`nothingSent: true`).
- **Secure screens**: `FLAG_SECURE` (or a system secure screen) curtains the whole view: `privacyCurtainActive: true, secureScreenDetected: true, elements: []`, no image. `v0.1.0-alpha.20` filters hidden Samsung One UI / Fold windows and parses Samsung OEM bare-hex `FLAG_SECURE` window flags accurately. The host's own curtain on an unlocked Android screen whose only finding is `FLAG_SECURE` is opt-in (Settings -> Devices, `phoneSecureScreenCurtain`, off by default); with it off the sidecar runs with `--allow-flag-secure` (`flagSecureAllowedByHost` / `flagSecureWindow: true`), allowing AX observation while screenshots remain withheld/black. A password field (for example an HTML `<input type="password">`) masks only its area: `privacyCurtainActive: false, hasPasswordField: true, maskedRegions: [...]`; the screenshot returns only with those regions blacked out, else `imageIncluded: false`, and typing into it is refused `secure_field_requires_fill_secret` (use `phone.fillSecret`).
- **Observe before acting**: always call `await phone.observe()` before tapping `@eN` / `@eN-sK` snapshot-pinned refs (`obs.ref(n)` / `expected_observation_id`). Re-observe after transitions or fold/unfold geometry changes.
- **Edge swipes**: use `phone.swipe({ x, y }, { x, y }, { durationMs, motion, edge })` for `Home`, `App Switcher`, `Control Center`, and `Notification Center`, then settle and `await phone.observe()`.
- **Screen orientation**: read orientation with `await phone.describe()`; after rotating a simulator or emulator (via the Device panel or `xcrun simctl`/`adb` fallback), call `await phone.observe()` for updated geometry.
- **Korean / CJK IME**: type via `await phone.type(target, text)` and verify composed text visually with `await phone.observe({ screenshot: true })` before submitting.
- **Recovery playbooks** (details in `references/phone.md`):
  - **Locked device**: stop mutating input, tell the person to unlock or authenticate on the phone, then call `await phone.waitAuth(reason, { timeoutMs? })`: GOAT releases its input session, refuses agent input and resolves only after it saw the lock screen and then the phone unlocked. In-app password or Face ID prompts on an unlocked phone end `wait_auth_unverified`: ask the person and end the turn. On `wait_auth_timeout` or `wait_auth_unverified` end the turn and ask again.
  - **USB / Wi-Fi disconnect**: stop input, inspect `device.list` / `screen.discover()`, report the drop, and wait for reconnect before rebinding.
  - **Android OEM limits**: handle OEM `INJECT_EVENTS` blocks (report required Developer Options toggle and stop) and Samsung `semclipboard` restrictions (fall back to IME-safe typing and verify readback).
"#;

/// Returns the rendered body for the built-in `phone-use` skill.
pub fn phone_use_skill_md() -> String {
    PHONE_USE_SKILL_MD.to_owned()
}

/// Formats `PHONE_USE_SKILL_CORE` and, when `skill_path` is a non-empty single-line path,
/// appends a compact home-compressed pointer to `phone-use/SKILL.md`.
pub fn phone_use_skill_pointer(skill_path: Option<&Path>) -> String {
    let mut out = PHONE_USE_SKILL_CORE.to_owned();
    if let Some(path) = skill_path {
        let clean_path = crate::skills::compress_path_for_prompt(path);
        if !clean_path.is_empty() {
            out.push_str(&format!(
                " Guide: {clean_path} (read when needed or on error)."
            ));
        }
    }
    out
}
