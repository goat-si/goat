# 2026-12-09 Pen 2 cross-machine phone relay (P1)

Branch `goat2_pen2_phone_relay`, base `origin/goat2` @ `50b1d8176d`.

## Audit (gap on origin/goat2)

- The home window reaches another machine's device service only through `device_settings` with `machine`
  (`ClientFrame::DeviceSettings`, `crates/goat2-contracts/src/subscribe/client_frame_thread_lifecycle.rs`),
  forwarded as `PeerRpcBody::UiSettings` (`crates/goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs`
  `ui_remote_settings`, surface `Devices`, capability `ui_remote_settings.devices/1`) and run on the owner by
  `crates/goat2-host-core/src/core/commands/device_settings.rs`. Its steps are state, list, configure and the
  physical iOS list/control mode: no picture, no input, no secure-screen state.
- #4605's `RemoteDeviceView` polls `{kind: "state"}` only and says "no device stream crosses Pen 2".
- Local live view and input go browser -> `/api/device-hub/*` (MJPEG/WebRTC/HEVC, hub input sockets) and
  `/api/device/physical-ios/{udid}/input`; none of it is reachable from another machine.
- Secure screen: physical iOS refuses pixels/input with `PhysicalIosError::DeviceLocked` (`device_locked` /
  `secure_screen_active`) or `LockStateUnknown`; Android `FLAG_SECURE` is not detected anywhere in the host.

## Plan

1. Contracts (`crates/goat2-contracts/src/device_settings.rs`, additive):
   - `DeviceSettingsRequest::PhoneFrame { hostId?, deviceId }`: one latest picture of a device there.
   - `DeviceSettingsRequest::PhoneInput { hostId?, deviceId, input }`, `PhoneRelayInput` =
     `tap {x,y}` | `swipe {x1,y1,x2,y2,durationMs?}` (normalized 0..1) | `pressKey {key}` (DOM key names,
     `Escape` included) | `button {name: home|back|appSwitcher}` | `releaseHid`.
   - Answers: frame `{secureScreen, reason?, frame?: {mimeType, width?, height?, dataBase64}}`; pixels are
     never sent while `secureScreen` is true. Input `{accepted: true}` or an error whose reason carries
     `device_locked` / `secure_screen_active` (the codes #4605's latch already reads).
2. Capability `ui_remote_settings.devices.phone_relay/1` (`MESH_CAP_UI_REMOTE_PHONE_RELAY`), advertised by
   the owner, parsed in the handshake, new `RemoteMachineSurface::PhoneRelay`; the sending host refuses
   `remote_outdated` before dialing a peer without it (a devices/1-only peer would decode the new kinds as a
   bad frame). `PhoneInput` needs thread-control trust; workers, voters and phones stay refused.
3. Owner side (`crates/goat2-host-device/src/device/phone_relay.rs`): frame = physical iOS screenshot (lock /
   secure / unknown lock -> `secureScreen: true`, no pixels), simulator/emulator = hub screenshot; Android
   devices check the focused window's `FLAG_SECURE` through `dumpsys window` first and withhold on secure or
   unknown. Input = physical iOS `send_input` as operator (Escape -> `escape`), `releaseHid` -> backend
   release; simulators/emulators through the hub input sockets the web client uses (iOS tagged HID messages
   after input admission, Android JSON with Escape -> `back`). Frames over 4 MiB are refused.
4. Answer path: the frame's `dataBase64` skips the peer secret string filter (binary, not text) and is put
   back after it; everything else still passes it.
5. Red-first tests: two-host `crates/goat2-host/tests/remote_devices.rs` (frame relayed from B's fake hub,
   Escape and tap reach B's hub input socket, older peer -> `remote_outdated`, input refused without thread
   control and for worker/voter/phone), device-crate unit tests for the physical iOS lock -> secure state and
   the Android `dumpsys` parser.

Out of scope (follow-up): web client wiring of the remote live picture and input in `RemoteDeviceView`
(`apps/web`, needs screenshots; the TS types `PhoneRelayInput`/`PhoneRelayFrame` are generated); physical Android
input (operator control grants there), continuous push streaming over `/mesh/panel_stream`. Until the web wiring
lands nothing in the app sends the new kinds, so the relay is invisible to people.

## A-gate (gpt-6.1-terra xhigh)

Round 1 (plan) P1s and how the build answers them:

1. Frame trust: `phoneFrame` and `phoneInput` both need `ControlThreads` on the owner (`needs_thread_control`).
2. Android race: pixels go only when `dumpsys window windows` reads, before and after the capture, show the same
   window list and no `FLAG_SECURE` window (any window, not only the focused one); unknown formats withhold.
3. Dedupe: `phoneInput` is a keyed write (`changes_setup`), `device_settings` request keys are scoped per Pen-proved
   peer on the owner, `phoneFrame` reruns.
4. Filter: only `/deviceSettings/frame/dataBase64` of a `phoneFrame` answer skips the peer secret filter; it is
   always a JPEG the owner decoded (bounded PNG) and re-encoded, so text chunks and trailing bytes never cross.
5. Web wiring: documented follow-up (above).

## C-gate

Round 1 P1s fixed: Android parser reads whole `Window #` records and fails closed (`pfl=` alone, missing or unknown
flags); Android input is refused while secure or unknown; iOS Simulator input waits for the helper's screen config,
honours `inputUnavailable` and remaps touches for rotation like the web client's `rawPoint`; input is `accepted` only
after the hub answers or ends the socket after our close (else `unknown_outcome`). P2 noted, not fixed: iOS
Simulator keys take letters, digits and named keys only (punctuation refused); the hub screenshot body is bounded
after it is read (`RELAY_SOURCE_MAX_BYTES`).

Round 2 P1s fixed without a third round (repo rule: at most two): Android pictures are taken with
`adb exec-out screencap -p` as the shell user, which blanks every `FLAG_SECURE` layer at capture time, so a secure
window that comes and goes mid-capture never shows (the `dumpsys` reads stay as the state report); input counts as
delivered only on the hub's close answer (a reset or bare end is `unknown_outcome`, tested). Decision, not a fix:
the iOS Simulator has no lock or secure-screen signal, so its pictures are sent (as the local Device tab shows them)
and the contract says so instead of promising a guarantee it cannot give; withholding them would leave simulators
with no remote picture at all.

## Verification

- Red first: `eb5356b9d9` (5 new two-host tests failing on the stubbed owner).
- `cargo test -p goat2-host --test remote_devices`: 12 passed (3 repeat runs of the 11 before the last test: all green).
- `cargo test -p goat2-host-device --features test-support -- phone_relay`: 5 passed.
- `GOAT2_CONTRACTS_BLESS=1 cargo test -p goat2-contracts --test generated`, then without bless: 6 passed.

NOT RUN: a live two-machine mesh with a real simulator, emulator or iPhone; Android `dumpsys` output from real
devices beyond the formats in the unit tests; full workspace CI.
