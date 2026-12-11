# Phone use guide and failure recovery playbooks (PhoneUseGuide)

Runtime patterns, safety boundaries, and recovery playbooks for driving mobile devices through `screen.phone()` inside `goat_screen_run` (physical iPhone over USB/Wi-Fi, iOS Simulator, and Android / foldable multi-display via GOAT's pure-Rust `agent-iphone` engine).

## 1. Surface discovery, binding, and exact API

- Inspect connected devices with `device.list` (via `goat_call`) or `await screen.discover()`, then bind inside `goat_screen_run`:
  - `const phone = await screen.phone()` (auto) or `await screen.phone("udid")` / `await screen.phone({ deviceId })` (`device_id` / `target` aliases accepted).
- **Defaults**: device support and agent device access are on by default, so simulators and emulators are ready at once (a person can turn either off in Settings -> Devices). Physical iPhones and Android phones stay read-only until the person enables control for that phone in Settings -> Devices / the Device panel.
- **Claiming control**: before any mutating call, run `await phone.claimControl()` with **ZERO arguments** — never pass guest `preempt` or `owner` options (refused unsent; the host derives ownership and enforces operator-only control leases). Release with `await phone.releaseControl()` (0 args) or halt immediately with `await phone.emergencyStop()` (0 args).
- **CRITICAL ARG-ORDER TRAP**:
  - `await phone.type(target, text)` is **TARGET FIRST, TEXT SECOND** — OPPOSITE of `tab.type(text, target)` and `app.type(text, target)`!
  - `target` must be an `@eN` ref string, `{ ref: "@eN", snapshotId? }`, or `obs.ref(n)` handle (never `{ x, y }`).
- **Complete `Phone` method surface**:
  - `await phone.describe()` (0 args) — device geometry, orientation, lock & control state.
  - `await phone.observe({ includeMedia?, screenshot?, maxElements? })` (`maxElements`: `1..512`) — returns `{ snapshotId, elements, ..., ref(idOrIndex) }`.
  - `await phone.tap(target)` — accepts `"@eN"`, `{ ref: "@eN", snapshotId? }`, `obs.ref(n)`, or `{ x, y }`.
    A ref tap the driver refuses with `target_covered` for an element of the same window is rechecked on that snapshot: when only enclosing containers (a full-screen `tab`, window or navigation bar) sit over the element's center, GOAT taps that center and the reply carries `coverRecheck`; under the keyboard, an alert, a sheet, another control or an element of a higher window layer it stays refused with nothing sent.
  - `await phone.type(target, text)` — target first, text second.
  - `await phone.swipe({ x, y }, { x, y }, { durationMs?, motion?: "flick" | "place", edge?: "none" | "top" | "bottom" | "left" | "right" })` (`durationMs`: `1..30000`).
  - `await phone.press(button)` — hardware/system button (`"home"`, `"lock"`, `"volume_up"`, `"volume_down"`, `"back"`).
  - `await phone.openApp(bundleId)` — launch/activate an app by bundle/package ID.
  - `await phone.fillSecret(handle, mode?, target?)` — `mode`: `"keypad"` (default), `"ax_press"`, or `"text"`; `target`: the secure field or keypad from the current observation (`obs.ref(n)`, `"@eN"`, `{ ref, snapshotId? }`). A text fill on an unlocked screen needs the target (login pages: `await phone.fillSecret(secretRef, "text", obs.ref(n))` with the password field's ref). Plaintext is never echoed to JS, observations, logs, or chat.
  - `await phone.claimControl()`, `await phone.releaseControl()`, `await phone.emergencyStop()` — all take 0 arguments.

## 2. Fail-closed safety, refusal codes & uncatchable `taint_abort`

- **Privacy curtain & secure surfaces**: `AXSecureTextField` (iOS) and `FLAG_SECURE` windows (Android) fail closed. Never read, screenshot-scrape, or bypass password, passcode, banking, or biometric surfaces.
- **Lock screen & biometrics**: when `locked: true`, `wait_auth_pending`, or Face ID / Touch ID / passcode / CAPTCHA appears, stop immediately and ask the human to unlock or authenticate. Then hand the phone over with `await phone.waitAuth(reason, { timeoutMs? })` (1000..120000 ms, default 60000): GOAT releases its input, refuses agent input with `wait_auth_pending`, and resolves `{ authenticated: true }` only after it saw the lock screen and then the phone unlocked (each on two observations in a row). The resume token never reaches the cell. `wait_auth_timeout` (still locked) and `wait_auth_unverified` (no lock screen seen, e.g. an in-app password prompt) close the handoff with no input sent (`effectStarted: true`, the input session was released): end the turn and ask again.
- **Incoming calls & banners**: `incoming_call_active` (`call_guard`) blocks input during an incoming call, and `banner_guard` protects top notification banners (`y < 0.16`) from accidental taps.
- **Uncatchable `taint_abort` (Readback Honesty)**: after any `unverifiable` or `unknown` / `unknown_outcome` phone mutation, the host immediately aborts the cell with `abortReason: "taint_abort"` (`poisoned: true`), piercing guest `try / catch`. Subsequent mutations refuse with `tainted_session` until a fresh `await phone.observe()` clears taint. Never blindly resend a tap or text input.
- **Phone refusal codes (all 13 engine codes + host policy codes)**:
  - Engine refusals: `privacy_curtain_active`, `stale_control_epoch`, `control_locked` (also `missing_control_epoch`), `control_paused` (also `device_paused`), `emergency_stopped`, `tainted_session`, `stale_reference` (`stale_snapshot` / `no_active_snapshot` / `element_not_found`), `wait_auth_pending`, `incoming_call_active`, `no_secure_target_detected`, `device_not_found`, `invalid_argument`, `policy_denied` (fallback `phone_refused`).
  - Secret-fill target refusals (nothing sent, no taint): `secure_target_required` (text fill without the secure field as target), `target_not_secure_field` (the target is not a password field), `keypad_target_required` (keypad fill without the keypad on screen), `no_secure_target_detected`, `secret_scope_mismatch`; a screen that changed since the observation is `stale_reference`. Observe again and pass the right target.
  - Host policy gates: `computer_use_emergency_stopped`, `device_support_disabled`, `device_agent_access_disabled`, `device_control_unapproved`, `control_disabled`, `phone_access_policy_unconfigured`.

## 3. Practical recipes

### Observe-first & snapshot-pinned refs (`@eN` / `@eN-sK`)
- Always call `const obs = await phone.observe()` before tapping or typing.
- Hold elements across awaits with `obs.ref(n)` (or pass `"@eN"` / `{ ref: "@eN", snapshotId }` pinned to the current snapshot / `expected_observation_id`). After any navigation, dialog, or fold/unfold geometry change, earlier refs expire (`stale_reference`, nothing sent); call `await phone.observe()` for fresh refs.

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

### Korean / CJK IME input & readback verification
- Mobile IMEs (iOS Hangul / CJK keyboards and Android IMEs) compose syllables across keystrokes and may leave uncommitted preedit text or autocomplete bars.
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
- **OEM `INJECT_EVENTS` blocks** (MIUI / HyperOS "USB debugging (Security settings)", ColorOS / Realme "Disable permission monitoring", OneUI / Vivo input guards): if touch/key injection fails with `INJECT_EVENTS` or `permission_denied`, stop looping retries, tell the person which OEM Developer Options toggle is required, and stop.
- **Samsung `semclipboard` / clipboard restrictions**: Samsung OneUI and Android 10+ background clipboard restrictions can reject clipboard-based paste (`semclipboard` / `SecurityException`). Fall back to IME-safe text input (`phone.type(target, text)`), verify composed Korean/CJK text via readback (`phone.observe({ screenshot: true })`), and report cleanly if the field rejects all permitted input paths.
