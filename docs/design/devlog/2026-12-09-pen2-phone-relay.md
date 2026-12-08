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

Out of scope (follow-up): web client wiring of the remote live picture (`apps/web`, needs screenshots);
physical Android input (operator control grants), continuous push streaming over `/mesh/panel_stream`.
