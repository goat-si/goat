# Phone use guide and failure recovery playbooks (PhoneUseGuide)

Runtime patterns, safety boundaries, and recovery playbooks for driving mobile devices through `screen.phone()` inside `goat_screen_run` (physical iPhone over USB/Wi-Fi, iOS Simulator, and Android / foldable multi-display via GOAT's pure-Rust `agent-iphone` engine).

## 1. Surface discovery, binding, and exact API

- Inspect connected devices with `device.list` (via `goat_call`) or `await screen.discover()`, then bind inside `goat_screen_run`:
  - `const phone = await screen.phone()` (auto) or `await screen.phone("udid")` / `await screen.phone({ deviceId })` (`device_id` / `target` aliases accepted).
- **Defaults**: device support and agent device access are on by default, so simulators, emulators, and USB-connected physical phones start ready for agent control (unless a person disabled or revoked that phone in Settings -> Devices). Wi-Fi physical phones start read-only until the person enables control for that phone in Settings -> Devices / the Device panel.
- **Backgrounded / zero-focus-steal iOS Simulator operation (`v0.1.0-alpha.23+`)**: iOS Simulators are driven headlessly in the background without bringing `Simulator.app` or `DeviceHub.app` (Xcode 27+) to front, using native CoreSimulator XPC + `IOSurface` framebuffer screenshots + `CoreDevice UniversalHID`. If headless HID is unavailable, Phone Use fails closed with `background_hid_unavailable` (`nothingSent: true`) instead of stealing macOS focus.
- **Claiming control**: before any mutating call, run `await phone.claimControl()` with **ZERO arguments** — never pass guest `preempt` or `owner` options (refused unsent; the host derives ownership and enforces operator-only control leases). Release with `await phone.releaseControl()` (0 args) or halt immediately with `await phone.emergencyStop()` (0 args).
- **CRITICAL ARG-ORDER TRAP**:
  - `await phone.type(target, text)` is **TARGET FIRST, TEXT SECOND** — OPPOSITE of `tab.type(text, target)` and `app.type(text, target)`!
  - `target` must be an `@eN` ref string, `{ ref: "@eN", snapshotId? }`, or `obs.ref(n)` handle (never `{ x, y }`).
- **Complete `Phone` method surface**:
  - `await phone.describe()` (0 args) — device geometry, orientation, lock & control state.
  - `await phone.observe({ includeMedia?, screenshot?, maxElements? })` (`maxElements`: `1..512`) — returns `{ snapshotId, elements, viewport: { width, height }, coordinateSpace: "logical", imageWidth?, imageHeight?, ..., ref(idOrIndex) }`. `viewport` is in logical points matching `phone.tap({ x, y })` / `phone.swipe(...)`; `imageWidth`/`imageHeight` are the attached screenshot's pixel dimensions (pass `{ coordSpace: "screenshot" }` when reading points directly from a screenshot). When one cell takes several screenshots without naming them, only the latest capture attaches and the result reports `screenshotsDropped` / `droppedImageRefs` / `screenshotHint`; pass each capture to `screen.emitImage(obs)` or return the observations / `imageRef`s to keep all of them within the cell's 2 MiB `imageBytes` budget.
  - `await phone.tap(target)` — accepts `"@eN"`, `{ ref: "@eN", snapshotId? }`, `obs.ref(n)`, or `{ x, y }`.
    A ref tap the driver refuses with `target_covered` for an element of the same window is rechecked on that snapshot: when only enclosing containers (a full-screen `tab`, window or navigation bar) sit over the element's center, GOAT taps that center and the reply carries `coverRecheck`; when a non-enclosing sibling (such as a left navigation drawer over a fullscreen dismiss scrim) covers the target center while leaving an exposed strip, GOAT probes and taps an exposed non-occluded point inside the target; under a secure/password element covering either the center or the exposed strip, it stays refused fail-closed with nothing sent.
  - `await phone.type(target, text)` — target first, text second.
  - `await phone.swipe({ x, y }, { x, y }, { durationMs?, motion?: "flick" | "place", edge?: "none" | "top" | "bottom" | "left" | "right" })` (`durationMs`: `1..30000`).
  - `await phone.press(button)` — hardware/system button (`"home"`, `"lock"`, `"volume_up"`, `"volume_down"`, `"back"`).
  - `await phone.pressKey(key)` — keyboard key (`"enter"`, `"delete"`, `"tab"`) or modifier key chord (e.g. `"cmd+a"`, `"cmd+c"`) on iOS Simulator / iOS when the sidecar advertises `keyChords` (`v0.1.0-alpha.19+`; older sidecars refuse with `unsupported_key_chord`, `nothingSent: true`).
  - `await phone.openApp(bundleId)` — launch/activate an app by bundle/package ID. On `launch_rejected` (`nothingSent: true`, untainted), allowlisted Apple/CoreSimulator error domains (`FBSOpenApplicationServiceErrorDomain`, `RBSRequestErrorDomain`, `NSOSStatusErrorDomain`, `CoreSimulator.SimError`, `SimErrorDomain`) and numeric error codes are surfaced in sanitized form without leaking raw paths or stderr.
  - `await phone.fillSecret(handle, mode?, target?)` — `mode`: `"keypad"` (default), `"ax_press"`, or `"text"`; `target`: the secure field or keypad from the current observation (`obs.ref(n)`, `"@eN"`, `{ ref, snapshotId? }`). A text fill on an unlocked screen needs the target (login pages: `await phone.fillSecret(secretRef, "text", obs.ref(n))` with the password field's ref). Plaintext is never echoed to JS, observations, logs, or chat.
  - `await phone.claimControl()`, `await phone.releaseControl()`, `await phone.emergencyStop()` — all take 0 arguments.

## 2. Fail-closed safety, refusal codes & uncatchable `taint_abort`

- **Privacy curtain & secure surfaces**: `AXSecureTextField` (iOS) and `FLAG_SECURE` windows (Android) fail closed. `v0.1.0-alpha.20` filters hidden Samsung One UI / Fold windows and parses Samsung OEM bare-hex `FLAG_SECURE` window flags accurately. The host's own Android `FLAG_SECURE` curtain is opt-in (Settings > Devices > Curtain secure Android screens, `phoneSecureScreenCurtain`, off by default): with it off, the sidecar runs with `--allow-flag-secure` (`flagSecureAllowedByHost` / `flagSecureWindow: true`), allowing AX observation on an unlocked Android screen whose only finding is `FLAG_SECURE` while screenshots remain withheld/black (the device itself may still refuse input there). Never read, screenshot-scrape, or bypass password, passcode, banking, or biometric surfaces.
- **Lock screen & biometrics**: when `locked: true`, `wait_auth_pending`, or Face ID / Touch ID / passcode / CAPTCHA appears, stop immediately and ask the human to unlock or authenticate. Then hand the phone over with `await phone.waitAuth(reason, { timeoutMs? })` (1000..120000 ms, default 60000): GOAT releases its input, refuses agent input with `wait_auth_pending`, and resolves `{ authenticated: true }` only after it saw the lock screen and then the phone unlocked (each on two observations in a row). The resume token never reaches the cell. `wait_auth_timeout` (still locked) and `wait_auth_unverified` (no lock screen seen, e.g. an in-app password prompt) close the handoff with no input sent (`effectStarted: true`, the input session was released): end the turn and ask again.
- **Incoming calls & banners**: `incoming_call_active` / `active_call_in_progress` (`call_guard`) blocks input during an incoming or active call, and `banner_guard` protects top notification banners (`y < 0.16`) from accidental taps.
- **Uncatchable `taint_abort` (Readback Honesty)**: after any `unverifiable` or `Effect::Unknown` (`unknown_action_effect` / `unknown_outcome`) phone mutation, the host immediately aborts the cell with `abortReason: "taint_abort"` (`poisoned: true`), piercing guest `try / catch`. Subsequent mutations refuse with `tainted_session` until a fresh `await phone.observe()` clears taint. Never blindly resend a tap or text input.
- **Phone refusal codes (all 13 engine codes + driver/host policy codes)**:
  - Engine refusals: `privacy_curtain_active`, `secure_screen_detected` (also `secure_screen_active`), `stale_control_epoch`, `control_locked` (also `missing_control_epoch`), `control_paused` (also `device_paused`), `emergency_stopped`, `tainted_session`, `stale_reference` (`stale_snapshot` / `no_active_snapshot` / `element_not_found`), `wait_auth_pending`, `incoming_call_active` (also `active_call_in_progress`), `no_secure_target_detected`, `device_not_found`, `invalid_argument`, `policy_denied` (fallback `phone_refused`).
  - Driver & input-injector refusals (`nothingSent: true`): `input_injector_busy` / `driver_not_sent` (receipts may include `driverDiagnostics`; nothing was sent — wait briefly, call `phone.observe()`, and retry), `input_injector_unavailable` (Android/device input injection unavailable — check OEM/DEX settings or pairing readiness), `background_hid_unavailable` (headless iOS Simulator `CoreDevice UniversalHID` unavailable; fails closed without stealing macOS focus), `client_disconnected` (sidecar or device client disconnected before finishing; verify connection via `device.list` / `phone.observe()`), `operator_only` (only the human operator may stop/resume or manage the control lease), `ax_timeout` (retryable accessibility query timeout on observe), `target_obscured_by_ime` (target covered by the software keyboard — dismiss IME or scroll, then re-observe), and `unsupported_key_chord` (sidecar lacks `keyChords` capability from `v0.1.0-alpha.19+`). By contrast, `partial_touch_injection_refused` occurs after `ACTION_DOWN` was already accepted (best-effort `ACTION_CANCEL` sent, `Effect::Unknown` -> `taint_abort`; re-observe before acting again).
  - Slow or changing screens (nothing sent): `app_unresponsive` (the foreground app did not answer accessibility queries in time; a single `phone.press("home")` can still leave it on an unlocked phone), `stale_observation` (the screen changed since the observation; observe and act right away), `deadline_exceeded` (too little cell time left to see an input's outcome; physical phones need about 10 s per input, and `limits.cellWallMs` may raise a screen cell to 120 s). `phone.observe()` reports `privacyCurtainActive` from the same curtain input is refused on, with `privacyCurtainTrigger` (`emergency_stop`, `protected_step`, `paused`). An unplugged phone refuses `device_not_found` and releases this thread's control; `device.close({ deviceId, shutdown: false })` drops it from the open devices.
  - Secret-fill target refusals (nothing sent, no taint): `secret_handle_required` (secure operation requires a secret handle from `goat_handoff_create`), `secure_target_required` (text fill without the secure field as target), `target_not_secure_field` (the target is not a password field), `keypad_target_required` (keypad fill without the keypad on screen), `no_secure_target_detected`, `secret_scope_mismatch`; a screen that changed since the observation is `stale_reference`. Observe again and pass the right target.
  - Host policy gates: `computer_use_emergency_stopped`, `device_support_disabled`, `device_agent_access_disabled`, `device_control_unapproved`, `control_disabled`, `phone_access_policy_unconfigured`.

## 3. Practical recipes

### Observe-first & snapshot-pinned refs (`@eN` / `@eN-sK`)
- Always call `const obs = await phone.observe()` before tapping or typing.
- Hold elements across awaits with `obs.ref(n)` (or pass `"@eN"` / `{ ref: "@eN", snapshotId }` pinned to the current snapshot / `expected_observation_id`). After any navigation, dialog, or fold/unfold geometry change, earlier refs expire (`stale_reference`, nothing sent); call `await phone.observe()` for fresh refs.

### Keeping multiple screenshots in one cell
- By design, a completed cell that captures several screenshots without naming them only attaches its **latest** screenshot (preventing intermediate navigation captures from flooding context), and reports the omitted count in `screenshotsDropped`, `droppedImageRefs`, and `screenshotHint`. Incomplete cells and secret-fill cells attach no automatic screenshots.
- To keep every capture from a multi-step evidence cell (subject to the cell's 2 MiB `imageBytes` budget), call `screen.emitImage(obs)` after each `await phone.observe({ screenshot: true })`, or return the observation objects / `imageRef`s directly (`return { before, after }`).

### Edge swipes & system gestures
- Use `await phone.swipe(from, to, { durationMs, motion, edge })` with orientation-aware coordinates:
  - **Home**: swipe up from bottom edge (`edge: "bottom"`, `motion: "flick"`).
  - **App Switcher**: slower swipe up from bottom edge and pause (`edge: "bottom"`, `motion: "place"`).
  - **Control Center** (iOS) / **Quick Settings** (Android): swipe down from top-right (`edge: "top"`).
  - **Notification Center**: swipe down from top-left / top-center (`edge: "top"`).
- Wait for animations to settle (`await phone.waitStable()`) before calling `await phone.observe()`; wait for a screen with `await phone.waitFor(text)` / `await phone.waitGone(text)` (they only observe and send nothing; `waitGone` ends `wait_inconclusive` on a locked, secure or curtained screen).

### Screen orientation & rotation
- Call `await phone.describe()` to read the current orientation (`portrait`, `portrait_upside_down`, `landscape_left`, `landscape_right`) and screen geometry.
- On simulators and emulators, rotate from the Device panel (or via platform CLI fallbacks such as `xcrun simctl` or `adb` when needed), then call `await phone.describe()` and `await phone.observe()` so geometry and `@eN` element coordinates match the new orientation.
- On physical iOS, hardware orientation is accelerometer-driven; `phone.describe()` reports the current orientation (`portrait`, `portrait_upside_down`, `landscape_left`, `landscape_right`) for coordinate mapping.

### Korean / CJK / Emoji & SwiftUI `.searchable` IME input and readback verification
- On iOS (`v0.1.0-alpha.23+`), `phone.type(target, text)` writes Korean, CJK, emoji, and SwiftUI `.searchable` text via direct `AXValue` input with Hangul NFC/NFD normalization, avoiding clipboard round-trips and triggering zero "Allow Paste" prompts.
- Mobile IMEs (iOS Hangul / CJK keyboards and Android IMEs) can still compose syllables across keystrokes or show autocomplete bars on fields that fall back to key entry.
- Type with `await phone.type("@eN", text)` (target FIRST, text SECOND), then **always verify readback** with `await phone.observe({ screenshot: true })` before tapping Submit / Send.
- Never embed raw `\n` in chat drafts and never claim text landed without readback proof.

## 4. Failure recovery playbooks

### Locked device / biometric auth
- Symptom: `locked: true`, `wait_auth_pending`, `screen_locked`, or Face ID / Touch ID / passcode prompt.
- Recovery: stop mutating actions immediately, tell the person the device needs unlock/authentication, and end the turn so they can unlock and reply. Re-observe once unlocked.

### Disconnected USB / Wi-Fi pairing drop
- Symptom: `device_not_found`, `unavailable`, `runtime_unavailable`, or transport drop.
- Recovery: stop sending inputs immediately (never retry blind taps over a dropped transport). Check `device.list` / `screen.discover()`, report whether USB cable, trust prompt, or Wi-Fi tunnel dropped, and ask the person to reconnect or re-trust the host before rebinding `screen.phone()`.

### Android OEM `INJECT_EVENTS` & Samsung `semclipboard` restrictions
- **OEM `INJECT_EVENTS` blocks** (MIUI / HyperOS "USB debugging (Security settings)", ColorOS / Realme "Disable permission monitoring", OneUI / Vivo input guards): if touch/key injection fails with `INJECT_EVENTS`, `input_injector_unavailable`, or `permission_denied`, stop looping retries, inspect `driverDiagnostics` if present, tell the person which OEM Developer Options / DEX setting is required, and stop.
- **Samsung `semclipboard` / clipboard restrictions**: Samsung OneUI and Android 10+ background clipboard restrictions can reject clipboard-based paste (`semclipboard` / `SecurityException`). Fall back to IME-safe text input (`phone.type(target, text)`), verify composed Korean/CJK text via readback (`phone.observe({ screenshot: true })`), and report cleanly if the field rejects all permitted input paths.

### Busy injector, background HID, IME occlusion, `ax_timeout`, and `operator_only`
- **`input_injector_busy` / `driver_not_sent`**: nothing was sent (`nothingSent: true`; inspect `driverDiagnostics` for queue/backend details). Wait briefly, call `await phone.observe()`, and retry.
- **`background_hid_unavailable`**: headless iOS Simulator `CoreDevice UniversalHID` was unavailable; Phone Use failed closed without foregrounding `Simulator.app` / `DeviceHub.app` or stealing macOS focus (`nothingSent: true`). Verify simulator/CoreDevice readiness or restart the simulator, then retry `await phone.observe()`.
- **`partial_touch_injection_refused`**: a touch gesture failed partway through on Android after initial contact (`ACTION_DOWN` accepted); the sidecar emitted best-effort `ACTION_CANCEL` and returned `Effect::Unknown` with zero silent retries (`taint_abort`). Call `await phone.observe()` to verify screen state (and `await phone.releaseHid()` if needed) before acting again.
- **`client_disconnected`**: the sidecar or device client disconnected before finishing. Check `device.list` / `screen.discover()` and call `await phone.observe()` to verify connection state before retrying.
- **`secret_handle_required`**: secure input requires a secret handle from `goat_handoff_create` passed to `await phone.fillSecret(...)`; never type credentials with `phone.type()`.
- **`ax_timeout` on observe**: retryable with `nothingSent: true`; wait briefly and re-observe (if the foreground app is hung, `phone.press("home")` can leave it on an unlocked phone). By contrast, any `Effect::Unknown` (`unknown_action_effect`) triggers uncatchable `taint_abort` and requires a fresh `await phone.observe()` before acting again.
- **`target_obscured_by_ime`**: dismiss the software keyboard (Done key or Android `phone.press("back")`) or scroll the target clear of the IME, then call `await phone.observe()`.
- **`operator_only`**: only the human operator may stop or resume the device/control lease; inform the person and wait.

## 5. Fast mobile dev and visual iteration loop (avoid rebuild loops)

A full native build takes minutes; most UI edits never need one. Name the layer an edit changed, reload through the cheapest path that covers it, and check the result on the device that is already open through `screen.phone()`.

### Which reload an edit needs

| Edit | Reload path | Native build |
|---|---|---|
| JS, TS, TSX, styles, Metro-bundled assets (React Native / Expo) | Fast Refresh: save the file, Metro pushes the change | none |
| Dart (Flutter) | hot reload; hot restart when app state must reset | none |
| Swift / Objective-C views (iOS) | incremental Debug `xcodebuild`, or the project's hot reload | incremental only |
| Kotlin / Jetpack Compose (Android) | incremental Gradle, or a headless JVM screenshot test | incremental only |
| Native modules, Pods / Gradle dependencies, Expo config plugins, app config, entitlements, `Info.plist` / `AndroidManifest.xml` | one native build and reinstall | yes, once per change |
| Release-only behaviour (Hermes bytecode, minification, signing) | one Release build at the end | yes, once |

### React Native / Expo
1. Check whether a Debug dev client is already installed on the open device (`xcrun simctl get_app_container <udid> <bundleId>` exits non-zero when it is missing; `adb shell pm path <package>` prints nothing). Install plumbing like this is fine; UI steps still go through `screen.phone()`.
2. Compare the native fingerprint (`npx expo-updates fingerprint:generate --platform ios` or `--platform android`; `--platform` is required, or `eas fingerprint:generate --platform ios`) with the one recorded when that client was built. Same hash: reuse the client. Different hash or no client: build once (`npx expo run:ios` / `npx expo run:android`, Debug), record the new hash, and skip `expo prebuild --clean` unless the native config itself is broken.
3. Start Metro once in a background session (`npx expo start --dev-client`) and keep it running; for Android add `adb reverse tcp:8081 tcp:8081`.
4. Edit and save: Fast Refresh applies the change in about a second. When the screen does not change, read the Metro output (syntax error, red box, a module that failed to resolve) and fix that; reload the JS bundle from Metro if needed. Use `--clear` once only after Babel config or environment variables change.
5. Observe the result: `await phone.waitStable()`, then `await phone.observe({ screenshot: true })`.

### Native iOS (SwiftUI / UIKit)
- Build Debug for the simulator into one persistent folder and reuse it every time: `xcodebuild -workspace <App>.xcworkspace -scheme <App> -configuration Debug -destination 'platform=iOS Simulator,id=<udid>' -derivedDataPath <persistent dir> build`, then `xcrun simctl install <udid> <dir>/Build/Products/Debug-iphonesimulator/<App>.app` and launch it with `await phone.openApp(bundleId)`. Only changed files compile again.
- Tests: `build-for-testing` (incremental, same `-derivedDataPath`) after each edit, then `test-without-building -only-testing:<Target>/<TestClass>`; `test-without-building` alone reruns the last built binary and shows stale UI.
- Snapshot tests (swift-snapshot-testing) render views to PNG reference images in the simulator test host without driving the app UI; read the failure diff image instead of navigating to the screen.
- Hot reload (InjectionIII, HotReloadKit) applies Swift edits to the running app when the project already wires it in; do not add it unasked.
- Never `xcodebuild clean`, delete DerivedData or switch to Release for a UI tweak.

### Native Android (Kotlin / Jetpack Compose)
- `./gradlew :app:installDebug --build-cache` (add `--configuration-cache` when the project supports it) reuses the running Gradle daemon and compiles only what changed; stop the daemon you started (`./gradlew --stop`) when the task ends. A project whose build script cleans on every run (or builds on a dedicated machine) follows its own rule: build once per native change there and iterate on the JS or JVM layer.
- JVM tests (Robolectric, `:<module>:testDebugUnitTest`) check views without an emulator. Headless JVM screenshot tests render Compose and View UI to PNGs in seconds: Roborazzi (`recordRoborazziDebug` to update references, `compareRoborazziDebug` for diff images, `verifyRoborazziDebug` to fail on a difference) or Paparazzi (`recordPaparazziDebug`, `verifyPaparazziDebug`). Record only for an intended change.
- Compose Live Edit runs inside Android Studio; use it when a person drives the IDE.
- Never `./gradlew clean` or `assembleRelease` for a UI tweak.

### Flutter
- Keep one `flutter run -d <deviceId>` session alive. In an interactive terminal (a PTY session) `r` hot reloads and `R` hot restarts. Without a terminal, start it with `--pid-file <file>` and send SIGUSR1 to hot reload or SIGUSR2 to hot restart (`pkill -USR1 -F <file>`), or start `flutter run --machine -d <deviceId>` and send `[{"id":1,"method":"app.restart","params":{"appId":"<appId from the app.start event>","fullRestart":false}}]` on one stdin line (`fullRestart: true` for a hot restart); plain `r` written to a pipe never reaches the key reader.
- Hot reload does not rerun `main()`, `initState` or global initializers (hot restart does) and never covers native code. Stop and run again only after native, plugin or `pubspec.yaml` native changes. `flutter test` golden tests render widgets headless.

### Rebuild circuit breaker
1. Before a build, state which native layer changed since the last good build. Nothing changed: do not build; reload instead.
2. One build per native-layer state. On failure read the first real error (`error:` lines from `xcodebuild`, "What went wrong" from Gradle, the Metro terminal or red box), fix that cause, then build again.
3. The same failure twice in a row with nothing changed between: stop, report the log lines and your hypothesis, and ask. Never start a third identical run.
4. Clean steps (`expo prebuild --clean`, `gradlew clean`, deleting DerivedData, `pod deintegrate`, `expo start --clear`) are for a named cache fault, once, never a reflex.
5. "Cannot connect to Metro / development server" or a pairing failure is a connection problem: check Metro is running, `adb reverse`, the dev server address and the network. It is not a reason to rebuild.
6. Run a full Release build once, at the end or when Release-only behaviour is in question.
