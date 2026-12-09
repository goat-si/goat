# 2026-12-09 Remote Devices and Computer Use over Pen 2: default-allow host policy with opt-out, live video and control (plan)

Status: **P + A only** (plan and audit). No implementation in this entry. Base `origin/goat2` @ `6fcd7280ae`.
Class: **C4** (remote control of screens and phones, permissions, wire contracts, persisted settings).

## 1. Owner directive (2026-12-09)

1. A thread on another machine shows that machine's devices (simulators, emulators, physical phones) **live, and
   a person can steer them**, from Desktop, Web and Mobile. The dead end "Live video and control stay there; open this
   thread on <machine>" (`apps/web/src/i18n/translations/en/deviceUi.json:53`) goes away.
2. **Default is allow all (owner, 2026-12-09, "기본은 전부 허용이야"): opt-out, not opt-in.** On a trusted Pen 2 host
   (full Peer, ControlThreads) a person elsewhere can watch and steer its devices, its Computer Use desktop (#4146) and
   its GOAT browser tabs by default. A person on that host can opt **out** or revoke at any time, per surface, and the
   revocation takes effect at once. Lock fail-closed, blockSensitiveApps, per-device emergency stop, OS grants, per-app
   admission, auditing, privacy (Pause/Private/Stop) and Pen 2 peer trust stay enforced.
3. Also: the Settings > Devices OFF->ON footgun, physical **USB** phones `allowControl` default ON (with every
   existing guard kept), and a parity audit of remote Browser / Desktop live view and control against the same opt-in
   and the same Pen 2 frame/input transport.

## 2. What origin/goat2 has today (audit)

### 2.1 Devices across Pen 2

| Piece | Where | State |
|---|---|---|
| Remote Device tab | `apps/web/src/v1/seam/goat2/device/RemoteDeviceView.tsx:1-4,73-98` | Polls `device_settings {kind:"state"}` every 5 s (`REMOTE_DEVICE_TAB_POLL_MS`, :17). Status only; says no stream crosses Pen 2. |
| Picker | `apps/web/src/v1/seam/goat2/device/V1DeviceTab.tsx:3,14,35` | Remote thread -> `RemoteDeviceView`, local -> `DevicePanel` (hub URLs on this host only). |
| One-shot relay (contracts) | `crates/goat2-contracts/src/device_settings.rs:64-92` (`PhoneFrame`, `PhoneInput`), :94-136 `PhoneRelayInput` (tap, swipe, pressKey, button, releaseHid; 0..=10000 coords), :179-204 `PhoneRelayFrame` | Landed in #4633 (`542abc26aa`). **No client sends it** (`rg phoneFrame apps packages` finds only generated types). |
| Relay capability | `crates/goat2-host-peer/src/peer.rs:206` `ui_remote_settings.devices.phone_relay/1`; surface gate `crates/goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs:386,738` | Sending host refuses `remote_outdated` for an older owner. |
| Relay trust | `crates/goat2-host-peer/src/remote_settings.rs:385-392` (`needs_thread_control`) + `UiSettings` = `ManageSettings` | Full Peer role with ControlThreads. **No per-host opt-in.** |
| Owner relay | `crates/goat2-host-device/src/device/phone_relay.rs:503-576` (frame), :580-676 (input) | Physical iOS: screenshot, lock/unknown -> withheld. Android: `dumpsys window` before and after `screencap`, secure/unknown -> withheld. Simulator: hub screenshot, no secure signal. Input to physical iOS uses `RELAY_OWNER = "operator"` (:56, :598), i.e. **operator rights that bypass `allowControl`**; physical Android input refused `unsupported` (:609-616). JPEG re-encode, 4 MiB cap (:25). |
| Owner command | `crates/goat2-host-core/src/core/commands/device_settings.rs:86-98` | Runs the relay. |

**Finding F1 (security, existing):** `phoneInput` is live on goat2: any full Peer with ControlThreads can drive a
physical iPhone as operator (correction from the S12 build: the relay still honours the phone's `allowControl` and is
refused `control_disabled` on a read-only iPhone, `physical_ios_wiring_tests.rs` `phone_relay_withholds_a_locked_iphone_and_relays_its_input`), and the phone's host has no way to say no. Default-on is the owner's choice, but the
host's opt-out (S2) must cover this path before S5 makes it reachable, and viewers must not use it on an owner that
cannot enforce the opt-out (A-gate R1 #1).

### 2.2 Browser / Desktop live view across Pen 2 (the transport to reuse)

| Piece | Where |
|---|---|
| Client frames | `crates/goat2-contracts/src/subscribe/client_frame_machines.rs:452-518` `SubscribePreviewFrames {machine?, surface?, tabId?, bundleId?, target?, maxWidth 16..960, frameIntervalMs 100..60000}`; :521-603 `LiveViewTakeControl` / `LiveViewReleaseControl` / `LiveViewInput` (each with `machine?`) |
| Frame event | `crates/goat2-contracts/src/preview_frames.rs:82-125` `PreviewFrameEvent::Frame {seq, width<=960, height<=4096, mime, data (<=256 KiB decoded)}`; `PreviewFrameNoPicture` :37-47 (`Private`, `Paused`, `Stopped`, ...); `PreviewFrameSurface {Desktop, Browser}` :27-31 |
| Home host relay | `crates/goat2-host-ws/src/ws/remote_panel/stream.rs:513-606` (subscribe), :608-705 (take/release/input -> `route_remote_live_view_control`) |
| Owner side | `crates/goat2-host-ws/src/ws/peer/panel_stream.rs:252-290` (subscribe: `panel_peer_allowed` = ControlThreads + device id, `validate_peer_thread_cwd` Read, viewer slot), :293-360 (take/release/input: must watch the same thread+surface, cwd Write, auth re-checked after await), :660-690 (latest-only `Body::PreviewFrame` slot, gate-cancel before write), :729 (1 s keepalive, `PREVIEW_KEEPALIVE` `peer/panel.rs:227`) |
| Caps | `crates/goat2-host-ws/src/ws/mod.rs:203-207` `MAX_PREVIEW_SUBS_PER_CONNECTION = 4`, `MAX_PREVIEW_SUBS_PER_HOST = 16`; browser 4 fps default / 10 fps max (`crates/goat2-host-screen/src/screen/live_frames.rs:43-45`); desktop min 500 ms (`ViewerAsk::clamped`, `crates/goat2-host-cua/src/cua/live_frames/mod.rs:121`) |
| Host status | `crates/goat2-contracts/src/subscribe/host_frame_status.rs:388` `remotePreview`, :274 `remoteComputerUse`, :278 `remoteDevices`; set in `crates/goat2-host-ws/src/ws/feeds_status.rs:327-363` |
| Web | `apps/web/src/v1/seam/goat2/browser/RemoteBrowserLiveView.tsx` (view only, `machine` passed), `preview-sessions/livePictureSource.ts:114-191` (`machine` supported); `PreviewSessionPicture.tsx:246-252` `liveControlTarget` has **no `machine`**, so remote take-control is not wired in the web UI even though the hosts relay it. |
| Mobile (paired phone socket) | `crates/goat2-host-ws/src/ws/phone.rs:95-137` `MobileLiveView` from env `GOAT2_MOBILE_LIVE_VIEW` (default `BrowserView`; `Full` admits desktop and take control); policy :1366-1369 `orchestration:operate`. Mobile device previews (`apps/mobile/src/features/devices/*`) use the connected host's hub only. |

**Finding F2 (policy gap, existing):** remote Desktop (computer use) and Browser live view and takeover already
cross Pen 2 under ControlThreads trust alone, and a host has no switch to refuse them. #4146 asks for per-host
authority. Mobile's only gate is a process env var whose unset default (`BrowserView`) blocks desktop and takeover
(`phone.rs:81-137`). Paired phones reach each host directly (1 hop) and drive its devices through that host's own
HTTP/media routes (`apps/mobile/src/features/devices/PhysicalIosDevicePreview.tsx:57,81` `/api/device/physical-ios/*/screenshot|act`
through `penAwareFetch`; `DeviceStreamWebView.tsx:60-78` hub stream with media tickets,
`crates/goat2-host-device/src/device/media_tickets.rs`); `DeviceSettings` is `LocalUiOnly` on the phone socket
(`phone.rs:1148`).

### 2.3 Settings and agent access

- Footgun: `DeviceSettingsScreen.tsx:479`: OFF sends `{enableDeviceSupport:false, enableAgentDeviceAccess:false}`,
  ON sends `{enableDeviceSupport:true, onboardingCompleted:true}`, so agent access stays off after OFF->ON. The
  host already denies agents while support is off (`crates/goat2-host-device/src/device/mod.rs:906-909`
  `agent_access_allowed_for = enable_device_support && config_allows_project`), so clearing agent access on OFF
  buys nothing. The agent row sits at :571, below the platform, physical-device and per-device rows (:480-570).
- **Finding F3 (bug):** `crates/goat2-host-core/src/mcp/device_dispatch.rs:54-72,174-182,212-224`: a calling
  thread with **no registered project** (`resolve_caller_project` -> `None`: projectless thread, archived card,
  or a remote-launched thread whose project is unknown on that host) is refused `device_access_disabled` whatever
  the host setting says, with a message telling the person to flip a switch that is already on.
- Config: `crates/goat2-host-device/src/device/config.rs:24-54` (support and agent access default true, parse
  failure fails closed :57-81).

### 2.4 Physical phone control defaults

- iOS: `crates/goat2-host-device/src/physical_ios/mod.rs:343-346` `DevicePolicy {allow_control, paused}`
  default false; in-memory `policies` (:363, :530-537); `set_control_mode` :1417-1452 (revoke bumps the epoch,
  revokes leases, releases HID).
- Android: `crates/goat2-host-device/src/device/mod.rs:196-206` `android_control_grants` (in memory; restart,
  adb disconnect, device support off revoke all), overlay :3406-3418, operator route
  `android_routes.rs:353-410`.
- Kept guards: lock/unknown lock fail closed (`PhysicalIosError::DeviceLocked` / `LockStateUnknown`,
  `physical_ios/mod.rs:107-124`), `blockSensitiveApps` (`config.rs:36-38`, `physical_ios/mod.rs:522-529`),
  per-device pause and `emergency_stop_physical_sessions` (`device/mod.rs:3124`).

### 2.5 #4146

Open. `HostSettings.computer_use_enabled` defaults true (`crates/goat2-contracts/src/settings.rs:379-385`) and a
full-access agent can flip it through `environment.settings_update` (`crates/goat2-host-core/src/control/tests.rs:957-973`).
The issue asks for a per-host opt-in, a defined remote authority, a migration that keeps existing authorized
installs, and revocation.

## 3. Decisions (owner decided 2026-12-09: default allow all, person opt-out)

- **D1 Opt-out model.** New persisted host setting `remoteLiveAccess` (in `HostSettings`), one level per surface,
  **all default `control`** for fresh and existing installs (missing field reads `control`, like the other
  default-true host settings):

  | key | values | default | covers |
  |---|---|---|---|
  | `devices` | `off` / `view` / `control` | `control` | simulators, emulators, physical phones (remote Device tab, paired phones' device routes, `phoneFrame`/`phoneInput`) |
  | `desktop` | `off` / `view` / `control` | `control` | Computer Use live view and takeover (`surface: desktop`) |
  | `browser` | `off` / `view` / `control` | `control` | GOAT browser live view and takeover (`surface: browser`) |

  `view` admits `SubscribePreviewFrames` / `phoneFrame` / device screenshots; `control` also admits
  take/release/input, `phoneInput` and device actions. Checked on the **owning host** only. Peer trust is still
  required first (full Peer + ControlThreads; Worker/Voter/Phone-role peers never). The setting governs **remote**
  callers (Pen peers and paired phones); the host's own local UI is not affected.
- **D2 Who may change it.** Lowering (opt out / revoke) is allowed from any person-origin surface: the host's own UI,
  a paired phone with `settings:write`, or a full Peer's remote Settings page; it applies at once (S2). Raising it back
  is **person-origin only**: the host's own UI or a full Peer's remote Settings page (ManageSettings + ControlThreads,
  `ui_remote_settings.live_access/1`). **Agents never change it** (MCP `environment.settings_update` refuses the key for
  every caller, full-access included). Matches the 2026-12-07 "Remote machines" rule.
- **D3 #4146 `computer_use_enabled`.** Stays default `true` everywhere (servers included); existing values kept.
  The new piece is authority: **agents cannot turn it on** (refused `person_required`; turning it off stays allowed);
  a person can turn it on locally or from a full Peer's remote Settings. Remote desktop view/control is governed by
  `remoteLiveAccess.desktop` (D1); `computer_use_enabled = false` also ends remote desktop live view (nothing to show).
  #4146's Input Monitoring prompt is already handled by Lane MF; out of scope here.
- **D4 Mobile.** Production default follows `remoteLiveAccess`: with the default `control`, a paired phone gets device,
  desktop and browser view and takeover (scope `orchestration:operate` for control, as today, `phone.rs:1366-1369`).
  `GOAT2_MOBILE_LIVE_VIEW` stops being the production gate: unset means "follow the setting"; `off` / `browser`
  remain **development overrides that only narrow**. Phones stay 1-hop: a phone sees a host's devices by connecting
  to that host; it never pivots through one host to another (keeps `phone.rs:1140-1152`).
- **D5 Transport.** Continuous device video rides the existing preview path (`subscribe_preview_frames` on
  `/mesh/panel_stream` and the phone socket) with a new surface `device`, sharing viewer caps, latest-only slots,
  gate-cancel, keepalive, takeover leases and revocation. The one-shot `phoneFrame`/`phoneInput` is used **only** on an
  owner that also advertises `ui_remote_settings.live_access/1` (it proves the owner enforces the opt-out); an owner
  with only `phone_relay/1` gets `remote_outdated` ("update <machine> to watch its devices from here") (A-gate R1 #1).
- **D6 Person vs agent on a device.** A person's take-control pauses that device's agent session as the local
  Device panel's takeover does; release restores it. Person input never needs the device's `allowControl` (an
  agent grant) but needs `remoteLiveAccess.devices == control` and passes lock/secure/blockSensitiveApps gates.
- **D7 USB default ON.** Physical phones on **USB** start with agent `allowControl = true`; Wi-Fi transports stay
  read-only until granted. A person's Disable/Revoke is **persisted** so restart, replug or re-discovery never turns
  it back on. Agent device access (`enableAgentDeviceAccess`) stays default `true` (`config.rs:24-54`, unchanged).
- **D8 Rollout switch.** AGENTS.md: "Features split across lanes ship behind a switch until the last piece lands".
  The new device surface is advertised (`device_preview/1`, host status `remoteDevicePreview`) only when the build
  flag `remote_device_live` is on; it is turned on in the PR that lands the last of S2, S3, S4 and S5. While it is off,
  the owner also **refuses** `surface: device` frames server-side (`not_available`), whatever a client sends
  (A-gate R2 #2). S2 (opt-out enforcement for the surfaces already live) ships first and is not behind the switch.

## 4. Security invariants (every slice keeps these; reviewers check each)

1. **Owner decides.** Every remote view/control request (Pen peer panel stream, `UiSettings` device relay, and every
   paired-phone socket frame, device HTTP route, hub media ticket and hub WebSocket) is admitted on the owning host by
   `remoteLiveAccess[surface]` **and** the existing peer trust (`panel_peer_allowed`: ControlThreads + Pen-proved
   device id; `UiSettings` also ManageSettings). A viewer-side flag never grants anything.
2. **Revocation is immediate.** Lowering a level, revoking a peer, losing ControlThreads, device support OFF, the
   host's emergency stop or Stop/Private ends affected subscriptions (`NoPicture` `Stopped`/`Private` is written
   before any queued frame) and releases takeover leases (HID released) within one write; tested.
3. **No pixels while locked or secure.** Physical iOS: `DeviceLocked` / `LockStateUnknown` -> `NoPicture` with
   reason, no data. Android: `screencap` as shell user plus before/after `dumpsys`; unknown withholds. Same for
   input. iOS Simulator: no signal, documented (as #4633).
4. **blockSensitiveApps** applies to remote person input exactly as local (blocked bundle -> refused), and to
   frames when the foreground bundle is blocked (`NoPicture` `appNotApproved`).
5. **Agents never reach** take/release/input or the opt-in key (closed allowlists: `remote_panel.rs`
   `ALLOWED_PANEL_TYPES` stays UI-only, MCP `environment.settings_update` denies `remoteLiveAccess`).
6. **Bounded.** Frames: <= 960 px wide, <= 256 KiB, device interval >= 100 ms (simulator/emulator), >= 200 ms
   (physical iOS), >= 500 ms (physical Android, two `dumpsys` per frame); latest-only per subscription (no frame
   queue). Viewers: existing 4 per connection / 16 per host, plus **one capture loop per device** shared by its
   viewers. Input: one in-flight per lease, bounded queue (`LiveViewControlQueue`), <= 30 events/s per lease,
   swipe <= 5 s, text <= `LiveViewInputText` limit; overflow refused `rate_limited`, never queued unbounded.
   Takeover lease idles out after 120 s without input and on viewer disconnect / keepalive silence.
7. **Nothing secret crosses.** Frame data is a re-encoded JPEG without metadata; only that field skips the peer
   secret filter (as #4633 :4); no device names beyond what `DeviceSummary` already sends; logs carry no frames.
8. **Older peers fail closed:** `remote_outdated` before dialing a peer without the capability; an older owner
   never receives `surface: "device"` or the new input variant.
9. **Persisted state fails closed:** a `settings.json` that exists but cannot be parsed -> `remoteLiveAccess` all `off`
   (a missing field still reads `control`, the owner default); unreadable revoke list -> every physical phone read-only.
10. **Old receivers are not surprised.** New `NoPicture` reasons and `surface: device` are sent only to receivers that
   advertised they understand them (viewer hello capability `preview_no_picture/2`; phone hello capability); older
   receivers get the nearest existing reason (`RemoteAccessOff` -> `Stopped`, `DeviceLocked`/`SecureScreen` -> `Private`).
11. **Revoke wins races.** Device control grants, discovery auto-grants and revokes are serialised per stable device
   identity; a revoke first invalidates control in memory (epoch bump, leases revoked, HID released), then persists; a
   failed write keeps the device disabled and reports the error.

## 5. Contract and protocol changes

All additive, behind capabilities, closed (`deny_unknown_fields`), with golden fixtures and `GOAT2_CONTRACTS_BLESS`.

1. `crates/goat2-contracts/src/settings.rs`: `HostSettings.remote_live_access: RemoteLiveAccess
   {devices, desktop, browser: RemoteLiveLevel}` (`RemoteLiveLevel = off|view|control`), serde defaults per D1,
   default `control` for each, `HostSettingsPatch` field; validator refuses agent callers (S2).
2. `crates/goat2-contracts/src/preview_frames.rs`: `PreviewFrameSurface::Device`; new `PreviewDeviceTarget
   {hostId?: string(1..256), deviceId: string(1..256)}`; `SubscribePreviewFrames`, `LiveViewTakeControl`,
   `LiveViewReleaseControl`, `LiveViewInput` gain optional `device: PreviewDeviceTarget` (required iff
   `surface == device`, refused otherwise); `LiveViewInputEvent::Phone { input: PhoneRelayInput }` (valid only on
   `device`); `PreviewFrameNoPicture` gains `DeviceLocked`, `SecureScreen`, `RemoteAccessOff`.
   `PreviewFrameEvent::Frame` reused (width <= 960).
3. `crates/goat2-host-peer/src/peer.rs` (constants only in S1; **no slice advertises a capability before its
   enforcement is live**: S2 adds `live_access/1` to the advertised list (`peer.rs:349`) in the same commit that
   activates every check in S2, S3/S4 add `device_preview/1` only behind D8; A-gate R2 #2): `MESH_CAP_UI_REMOTE_DEVICE_PREVIEW = "ui_remote_panels.device_preview/1"`
   (device surface on the panel stream), `MESH_CAP_UI_REMOTE_LIVE_ACCESS = "ui_remote_settings.live_access/1"`
   (read/write the opt-in remotely). Handshake flags in `remote_dispatch/peer_handshake.rs` and `remote_dispatch.rs:233-237`.
4. `host_frame_status.rs`: `remoteDevicePreview: bool` (this host relays device live view), `remoteLiveAccess:
   RemoteLiveAccess` (this host's own levels, for its Settings page). Per-peer levels reach the viewer through the
   owner's answer (`NoPicture RemoteAccessOff` / `not_allowed reason=remote_live_access_off`), so the UI can say
   "Turn on remote control in <machine>'s Settings".
5. Phone socket (`ws/phone.rs`): `MobileLiveView` capabilities follow the persisted level (D4) and add
   `device_preview_frames` / `device_live_view_control`; phone policy for `SubscribePreviewFrames{surface: device}`
   = `orchestration:read`, device take/release/input = `orchestration:operate`; `DeviceSettings` without `machine`
   `{kind: state}` becomes `orchestration:read` (lists that host's devices); setup changes stay `LocalUiOnly`.
6. Old-receiver mapping (§4.10): hello capability `preview_no_picture/2` for web/desktop hosts and phones.

## 6. Slices (parallel where marked)

Dependency graph (A-gate R1 #8): **S1** -> **S2** (enforcement) and, in parallel, S3, S4. S5 and S8 need S2+S3+S4.
S6, S7 and S10 need S2. S9 needs S5+S6. S11, S12, S13 need nothing and can start now. The device surface stays
behind `remote_device_live` (D8) until S2, S3, S4 and S5 have all landed.

```mermaid
flowchart LR
  S1 --> S2 & S3 & S4
  S2 --> S5 & S6 & S7 & S8 & S10
  S3 --> S5 & S8
  S4 --> S5 & S8
  S5 --> S9
  S6 --> S9
  S11
  S12
  S13
```

| Slice | Title | Class | Files (main) | Depends |
|---|---|---|---|---|
| S1 | Contracts + capabilities + host settings field | C4 | `goat2-contracts` settings.rs, preview_frames.rs, client_frame_machines.rs, host_frame_status.rs, codegen.rs, fixtures; `goat2-host-peer` peer.rs | - |
| S2 | Owner-side opt-in enforcement + revocation (all surfaces, incl. existing `phoneFrame`/`phoneInput`) | C4 | `goat2-host-ws` peer/panel_stream.rs, peer/mod.rs, live_view_control.rs, phone.rs; `goat2-host-core` core/commands/device_settings.rs, ws/remote_settings.rs, control (settings_update deny) | S1 |
| S3 | Device live frames hub + takeover on the owner | C4 | new `goat2-host-device/src/device/live_frames.rs`, phone_relay.rs (shared gates), mod.rs (pause/resume on person takeover); `goat2-host-ws` preview.rs, panel_stream.rs (device surface) | S1 |
| S4 | Home host relay for the device surface | C3 | `goat2-host-ws` remote_panel/stream.rs (subscribe/take/release/input with `device`, `remote_outdated`), feeds_status.rs (`remoteDevicePreview`) | S1 |
| S5 | Web remote Device tab live + control | C3 | `apps/web/.../device/RemoteDeviceView.tsx` (+ new `RemoteDeviceLive.tsx`), `preview-sessions/livePictureSource.ts` (device target), `host/client/watches.ts`, i18n 7 locales | S2, S3, S4 |
| S6 | Web remote Browser/Desktop take-control parity | C3 | `PreviewSessionPicture.tsx:246-252` (`machine` on `liveControlTarget`), `RemoteBrowserLiveView.tsx` (take/release/input), `packages/v1/client-runtime/src/goat2/liveViewMethods.ts` | S2 |
| S7 | Settings UI: "Remote access from other machines" (local + remote host) | C3 | new `apps/web/.../settings/RemoteLiveAccessSection.tsx` used by Devices and Computer use pages; remote write through `ui_remote_settings.live_access/1` | S1, S2 |
| S8 | Mobile: device + desktop live/control under the host policy | C3 | `crates/goat2-host-ws/src/ws/phone.rs` (D4 defaults, scopes), `packages/goat2-client` (watchCommands.ts, remoteCaps.ts, hostStatusFlags.ts), `apps/mobile/src/features/devices/*`, `features/browser/useGoat2LiveView.ts` | S2, S3, S4 |
| S9 | Remote "why" surfaces | C2 | RemoteDeviceView/Browser/Desktop show `remote_live_access_off` with the machine name and a link to that machine's Settings page | S5, S6 |
| S10 | #4146: computer use enable authority (agents cannot turn it on) | C4 | `goat2-host-core` control (deny agent raise), remote settings write path, tests | S2 |
| S11 | Settings > Devices footgun | C2 | `DeviceSettingsScreen.tsx:479,571`, `devicesSettingsPage.test.tsx` | - |
| S12 | Physical USB phones `allowControl` default ON + persisted revoke | C4 | `goat2-host-device` config.rs, physical_ios/mod.rs:343-346,530-537,1417-1452, device/mod.rs:196-206,1750-1810,3406-3418, android_routes.rs | - |
| S13 | Projectless-thread `device_access_disabled` fix | C2 | `goat2-host-core/src/mcp/device_dispatch.rs:54-72,174-182,212-224` | - |

### S1 Contracts (C4)
- Types in §5.1-5.4; `RemoteLiveLevel::allows_view/allows_control`; `PreviewDeviceTarget` validation (same
  `validate_udid` shape as `operations::validate_udid`).
- `SubscribePreviewFrames` deserializer refuses `device` without `surface: device` and vice versa; `LiveViewInputEvent::Phone` refused on other surfaces (contract test).
- Proof: `cargo test -p goat2-contracts` (fixtures for every new shape, old fixtures still decode),
  `GOAT2_CONTRACTS_BLESS=1` then plain run; `pnpm -r typecheck`.

### S2 Owner-side opt-in enforcement (C4)
- One helper `remote_live_allowed(host, surface, need: View|Control) -> Result<(), CommandError>` in
  `goat2-host-ws/src/ws/peer/mod.rs`, called in `panel_stream.rs:252` (subscribe, View), :293/:344 (take/input,
  Control; re-checked after each await like :315), and in `core/commands/device_settings.rs:86-98` (`PhoneFrame` View,
  `PhoneInput` Control, refusal reason `remote_live_access_off`).
- Revocation fence for one-shot and in-flight work (A-gate R2 #3): `RemoteLiveAccess` carries a per-surface
  generation bumped on every lowering (and on peer revoke / device support off). `PhoneFrame` reads the generation
  at admission and re-checks it after capture and immediately before the response is written; a changed generation
  drops the picture and answers `remote_live_access_off`. `PhoneInput` and `LiveViewInput` re-check it immediately
  before the irreversible send (hub socket write, physical iOS `send_input`, adb input), under the same per-device
  lock the revocation takes, so a lowering either happens before the send (input refused) or after it (input
  completes, then the lowering releases HID). Tests pause each operation at every await boundary (capture, encode,
  hub connect, send) with a fake device, lower the level, and assert no picture is written and no input sent after it.
- Watch `HostSettings` changes in the panel stream loop (beside `members.changed()` :96): a lowered level drops the
  affected subs, writes `NoPicture RemoteAccessOff`, calls `revoke_all_thread_tokens` / `revoke_and_rotate`.
- Paired phones (A-gate R1 #2): enforce the same level on **every** phone path to devices, not only socket frames:
  `MobileLiveView::admits` (:123-137); the device HTTP routes a phone reaches through Pen (`/api/device/physical-ios/{udid}/screenshot`,
  `/act`, `/input` WS, `/api/device/*` reads, `/api/device-hub/*` stream and input sockets) via one middleware that
  classifies the caller (local UI bearer = local, Pen-proxied phone or peer = remote) and checks `devices`
  view/control; media ticket minting (`device/media_tickets.rs`) checks it too and tickets are revoked when the level
  drops (open hub sockets for remote callers are closed). Inventory the routes in the PR description from the router,
  and add one bypass test per route (level `off` -> 403 `remote_live_access_off`; `view` -> actions 403).
- Phone identity and scope on every route (A-gate R2 #4): each device route and ticket declares its need: reads,
  screenshots, stream viewing = `orchestration:read`; actions, `/act`, `/input` WS, hub input sockets, take control =
  `orchestration:operate` (same scopes as the socket frames in §5.5, from `packages/v1/client-runtime/src/goat2/phonePolicy.ts`).
  The middleware binds the authenticated paired-phone identity and its scopes to the request; minted media tickets
  carry `(phone id, scope, surface generation)` and are checked on use (same phone, scope still granted, phone still
  paired, generation unchanged). Unpairing a phone or removing a scope revokes its tickets and closes its sockets. The
  default `control` level never widens a phone's scopes: level and scope must **both** allow. Tests: read-only phone
  refused on every action route and input ticket; revoked phone's live ticket and socket refused/closed; a ticket
  minted for phone A used by phone B refused.
- `environment.settings_update` (control) refuses `remoteLiveAccess` for agent callers; `ui_remote_settings` admits it
  only with `live_access/1`, ManageSettings + ControlThreads, person-origin.
- Tests (two-host, `crates/goat2-host/tests/remote_live_access.rs`): each surface x each level x
  {subscribe, take, input, phoneFrame, phoneInput}; lowering mid-stream ends the stream and lease (proves HID
  release); agent caller cannot raise; worker/voter/phone cannot raise; corrupt settings -> off, missing field ->
  control; an owner with only `phone_relay/1` is refused `remote_outdated` by the viewer's host (A-gate R1 #1, test
  with an old relay-capable fake owner); old receivers get mapped `NoPicture` reasons (§4.10).

### S3 Device live frames + takeover on the owner (C4)
- `DeviceLiveFrames` hub: one capture task per `(hostId, deviceId)` while >= 1 viewer; per-source interval floor
  (§4.6), each viewer gets latest-only via the existing preview slot; frames re-encoded to JPEG <= 960 px / 256 KiB
  (reuse `phone_relay::reencode_frame`, add downscale). Sources: simulator/emulator from the hub's MJPEG
  (`device/mjpeg.rs`) when available, else hub screenshot; physical iOS `screenshot_png` (serialised by
  `screenshot_lock`); physical Android `screencap` with the before/after `dumpsys` check.
- Secure/lock -> `NoPicture DeviceLocked | SecureScreen` (no data), re-checked every frame.
- Takeover: `LiveViewTakeControl{surface: device}` -> operator lease on that device (physical iOS
  `ControlLockTable`; hub devices: a person lease in `DeviceService`), agent session marked paused for the lease;
  `LiveViewInput{Phone}` -> `relay_phone_input` internals (refactored to take the lease), Control level + lock gates +
  blockSensitiveApps; physical Android person input enabled here through the same lease (today :609-616 refuses).
  Release / disconnect / revoke / idle -> `releaseHid`, agent resumed.
- Tests: frame hub shares one capture across 3 viewers; interval floors; secure-state toggling mid-stream never emits
  a frame while secure (fake probe); lease release on viewer drop; input rate limit; Android input path.
  Follows the "fake child + short deadline" rule (wait for the fake hub to prove it started).

### S4 Home host relay (C3)
- `remote_panel/stream.rs:513-705`: forward `surface: device` + `device` only to a peer advertising
  `device_preview/1`, else `remote_outdated` before dialing; key the control route by `(node, thread, surface, device)`.
- `feeds_status.rs`: `remoteDevicePreview: true`.
- Tests: `crates/goat2-host/tests/remote_devices.rs` additions (subscribe relayed, older owner refused, lease
  released when the viewer's socket closes).

### S5 Web remote Device tab (C3, UI: DESIGN.md + design-system.md first)
- `RemoteDeviceView` lists sessions as today, and for each device a live picture through
  `useLiveDesktopFrame` with `{surface:"device", device, machine}`; "Take control" / "Give back" chips; pointer ->
  tap/swipe in 0..10000 coordinates, keys (Escape included), Home/Back/App switcher buttons, `releaseHid` on blur.
- Owner with `device_preview/1`: the live stream. Owner with `phone_relay/1` **and** `live_access/1` but no
  `device_preview/1`: poll `phoneFrame` at <= 1 fps while visible, input through `phoneInput`. Owner with only
  `phone_relay/1`: refused `remote_outdated` ("Update <machine> to watch its devices from here"); the viewer's host
  enforces this too, and the old-owner refusal test stays (A-gate R2 #1).
- Locked/secure/off states say why (`deviceUi.remoteLocked`, `remoteSecure`, `remoteAccessOff`), never blank.
- Replace `deviceUi.remoteIntro` copy in all locales; remove the dead end.
- Proof: `pnpm --filter web test device`, typecheck, ratchets, Playwright run against a two-host fake, before/after
  screenshots.

### S6 Web remote Browser/Desktop take-control parity (C3)
- `PreviewSessionPicture.tsx:246-252`: include `machine` for remote cards (hosts already relay it); `RemoteBrowserLiveView`
  gains the same take/release/input as the local live view. Owner level `view` -> controls hidden with the reason.

### S7 Settings UI for the opt-in (C3)
- One section "Remote access from other machines" with three rows (Devices, Computer use, Browser), each
  Off/View/Control, on Settings > Devices and Settings > Computer use (local and remote-machine variants).
  Placed at the top of each page, under the main on/off switch. Raising shows one confirm line naming what becomes
  reachable; lowering applies at once.

### S8 Mobile (C3, PR boots `GOAT Dev iPhone` and attaches a simulator screenshot per AGENTS.md §8)
- Host: `MobileLiveView` default = follow `remoteLiveAccess` (D4), env only narrows; phone policy rows of §5.5;
  a packaged-default end-to-end test (`crates/goat2-host/tests/phone_live_view.rs`, no env set): device view, take
  control, input, and desktop takeover succeed; level lowered -> stream ends, lease released (A-gate R1 #5).
- goat2-client: `watchPreviewFrames` accepts `surface: device` + `device` (no `machine`: phones stay 1-hop); caps from hello.
- `RemoteDevicePreview.tsx` mirrors `PhysicalIosDevicePreview` UX with frames from the preview feed; take control
  through `liveViewControlQueue.ts`.

### S9 "Why" surfaces (C2)
- Every refusal `remote_live_access_off` renders "<machine> has not allowed remote <view|control> of <surface>. Turn it
  on in <machine>'s Settings > <page>." with a link that opens that machine's Settings page (remote settings exists).

### S10 #4146 (C4)
- `computer_use_enabled` stays default `true` (owner 2026-12-09); no migration.
- Agent callers cannot set `computer_use_enabled: true` (refused `person_required`); setting it false stays allowed;
  a person can set it from the host's UI or a full Peer's remote Settings.
- `computer_use_enabled = false` ends remote desktop live view and takeover at once (S2 revocation hook).
- Tests: agent raise refused (full-access included), agent lower allowed, person raise allowed locally and remotely.

### S11 Settings > Devices footgun (C2)
- `DeviceSettingsScreen.tsx:479`: OFF sends only `{enableDeviceSupport:false}` (host already denies agents while
  support is off, `device/mod.rs:906-909`), so ON restores the person's prior agent setting. Existing installs where
  OFF already cleared it: ON shows the agent row inline with a one-tap "Allow agents too" when `agentAccessEnabled` is
  false.
- Move `agent-device-access` (:571) directly under `device-support` (:477-479), above platform rows; when agent
  access is off, the row says what agents get (`device_access_disabled`) so the cause is visible above the fold.
- Test: OFF->ON keeps agent access; row order; no `enableAgentDeviceAccess` in the OFF request.

### S12 Physical USB phones allowControl default ON (C4)
- `PersistedDeviceConfig` gains `physical_control_revoked: BTreeSet<PhysicalDeviceKey>` (`ios:<udid>`,
  `android:<hardware serial>` or `android-adb:<serial>` when unknown); parse failure -> treat **all** as revoked.
- iOS: on discovery, a USB device (`wifi_host.is_none()`) not in the revoked set gets `allow_control = true` via
  `set_control_mode`; Wi-Fi stays false. Android: a USB transport (serial not `host:port`) not revoked gets a grant on
  discovery with its hardware serial; Wi-Fi stays read-only.
- Revoke (A-gate R1 #4): under a per-device-identity mutex shared with discovery auto-grant and Enable, first
  invalidate in memory (`allow_control = false`, epoch bump, leases revoked, HID released, Android grant removed),
  then persist the key; a failed write keeps the device disabled in memory and returns `settings_failed`. Discovery
  auto-grant re-reads the revoked set and the generation inside the same mutex, so a revoke that landed first always
  wins. Enable removes the key, then grants.
- Unchanged: lock fail-closed, blockSensitiveApps, per-device pause, emergency stop (which also does not clear
  `allowControl`, matching today), agent device access setting still required.
- Tests: fresh USB iPhone/Android -> allowControl true; Wi-Fi -> false; revoke survives restart and replug; corrupt
  config -> all read-only; emergency stop still halts; failed revoke write keeps the device disabled; a discovery pass
  racing a revoke never re-grants; Android identity change (same adb serial, new hardware serial) starts read-only.

### S13 Projectless threads (C4 after A-gate R1 #3: an authorization decision)
- Replace `resolve_caller_project -> Option<String>` with an outcome: `Project(id)` | `VerifiedProjectless` (active
  card, no `project_id`) | `Archived` | `UnknownCaller` (no card) | `MissingProject` (card names a project the store
  does not have) | `LookupFailed` (project store error).
- Only `Project(id)` (its override or the host default) and `VerifiedProjectless` (host default) can be allowed.
  `Archived` -> `thread_archived`; `UnknownCaller` / `MissingProject` / `LookupFailed` -> refused with their own reason
  and message (never the "turn the switch on" text). Applied at all three sites (`device_dispatch.rs:54-72`,
  `:174-182`, `:212-224`).
- Tests: every outcome x host default on/off x project override allow/deny, at all three sites.

## 7. Verification floor (per slice, before its PR)

- Rust: `cargo test -p <touched crates>` + the two-host suites (`goat2-host --test remote_devices`,
  `--test remote_live_access`, `--test remote_thread_view`, `--test phone_live_view`), `cargo fmt --check`,
  `cargo clippy -p <crates>`. Contracts: bless + plain run.
- TS: `pnpm -r typecheck`, `pnpm check:ratchets`, affected vitest suites; web/mobile UI with screenshots.
- Live: one two-machine mesh run (Mac with simulator + USB iPhone, Linux/Mac viewer) and one paired-phone run on a
  packaged default install: view, take, input, lock the iPhone mid-stream (picture withheld), opt out mid-stream
  (stream ends, HID released, phone's device routes refused). Record in this devlog.

## 8. Audit (A-gate)

### Owner decision folded in (2026-12-09, after the draft)

"기본은 전부 허용이야": default allow all, person opt-out. D1 (all surfaces default `control`), D3 (computer use
stays default on; only agent raise is refused), D4 (mobile follows the setting, env only narrows) were rewritten.
USB `allowControl` and agent device access default ON were already in the draft (D7).

### Round 1 (codex gpt-6.1-terra xhigh, thread thr_ffa3c63193493671dd25266b64b3a690): BLOCK, 6 P1 + 2 P2

| # | Sev | Finding | Fold |
|---|---|---|---|
| 1 | P1 | One-shot fallback on a `phone_relay/1`-only owner bypasses the host policy (operator iOS input) | D5: one-shot only with `live_access/1`; else `remote_outdated`; S2 test with an old relay-capable owner |
| 2 | P1 | Paired-phone device HTTP/media/hub routes are outside `MobileLiveView::admits` | F2 inventory; §4.1; S2 middleware on every device route + ticket minting + socket close on revoke, bypass test per route |
| 3 | P1 | Projectless fallback would also admit missing card/project and lookup errors | S13 rewritten with six outcomes, only verified projectless uses the host default; tests at all three sites |
| 4 | P1 | USB revoke persisted before invalidating; discovery race | §4.11; S12 revoke invalidates first, then persists, serialised per identity with discovery; failure keeps disabled |
| 5 | P1 | Mobile cannot reach control under the env default; `DeviceSettings` LocalUiOnly on phone | D4 production default follows the setting; §5.5 phone scopes; S8 packaged-default e2e test |
| 6 | P1 | Browser default contradicted opt-in | Resolved by the owner decision: every surface default `control`, opt-out per host |
| 7 | P2 | New `NoPicture` reasons reach old viewers/phones | §4.10 + §5.6: capability-gated, mapped to existing reasons for old receivers |
| 8 | P2 | Slice graph let UI ship before enforcement | Graph rewritten (S5, S8 need S2); D8 rollout switch `remote_device_live` |

GOAT 1 note from R1: v1 resolves device hub media through fresh scoped WebSocket tickets
(`packages/v1/client-runtime/src/state/deviceHubAccess.ts:1`); S2 checks the level at ticket minting and revokes
tickets on opt-out, so that path is covered.

### Round 2 (same reviewer, continued): BLOCK, 4 P1. Folded without a third round (repo rule: at most two rounds)

| # | Sev | Finding | Fold |
|---|---|---|---|
| 1 | P1 | S5 still told the client to use a `phone_relay/1`-only owner | S5 rewritten: one-shot only with `phone_relay/1` + `live_access/1`; relay-only owner refused, test kept |
| 2 | P1 | `live_access/1` could be advertised by an S1-only build; D8 only hid the feature | §5.3: S1 adds constants only, S2 advertises `live_access/1` in the commit that activates enforcement; D8 refuses `surface: device` server-side while off; mixed-version test (S1-only host advertises nothing new) |
| 3 | P1 | One-shot frame/input admitted before an opt-out could finish after it | S2 per-surface generation fence re-checked after capture, before the response write and before the irreversible send under the per-device lock; tests pause at every await |
| 4 | P1 | Paired-phone HTTP routes and tickets had no scope binding | S2: every route and ticket binds phone identity + read/operate scope; level and scope must both allow; tests for read-only, revoked and cross-phone tickets |

The reviewer confirmed round 1 #3 (S13), #4 (S12) and #5 (mobile default) resolved.

### Result

A-gate closed after two rounds with every P0/P1 folded into the plan text; no third round was run. The implementing
lanes' C-gates check the round 2 folds (§5.3 advertisement order, the S2 fence and phone scope binding, the S5
fallback) against the code.

## 9. Build: S11, S12, S13 (branch `goat2_remote_device_s11_s12_s13`)

Coordinator authorised B+C for the three slices that need no D2/D3 sign-off; S12 also covers the five state-machine
cases of the CU Next-Nightly audit (G2-1).

### S13 projectless threads (`crates/goat2-host-core/src/mcp/device_dispatch.rs`)

- `CallerProject` (`Project`, `Projectless`, `Archived`, `UnknownCaller`, `MissingProject`, `LookupFailed`) with a pure
  `classify` and `access_scope`; all three sites (`authorize_device_access`, `DeviceBackend::caller_refusal` before
  `agent_access_allowed`, `agent_target`) go through it. Only `Project` and `Projectless` reach the host/project
  setting (as `screen.phone()` already did, `core/phone_policy.rs:63-66`); the others are refused with
  `thread_archived`, `caller_unknown`, `project_missing`, `project_lookup_failed` (retryable), never the switch text.
- Red first: `screen::browser_helper_host_tests::device_access_follows_the_caller_outcome` failed on goat2
  (`left: Some("device_access_disabled")`, project-less thread with the host default on).

### S11 Settings > Devices (`apps/web/src/v1/seam/goat2/device/DeviceSettingsScreen.tsx`)

- Device support ON sends `{enableDeviceSupport, onboardingCompleted, enableAgentDeviceAccess: true}` (support on =
  Phone Use ready, owner default); OFF sends only `{enableDeviceSupport: false}` (the host already refuses agents while
  support is off, `device/mod.rs` `agent_access_allowed_for`). The agent switch moved directly under Device support.
- Red first: three `devicesSettingsPage.test.tsx` cases failed (ON body, OFF body, row order).
- Evidence: `apps/web/e2e/device-settings-agent-access.spec.ts` (1280x800, light and dark), before/after PNGs in the
  lane scratch folder; after: the agent switch is above the fold, asserted by the spec.

### S12 physical phones on USB (\`crates/goat2-host-device\`)

- \`config.rs\`: \`usbControlDefault\` (default true; false after an unreadable file, so a revoke it may have held is never
  undone) and \`physicalControlRevoked\`: \`ios:<UDID>\`, \`android:<adb serial>\`, \`android-hw:<ro.serialno>\` and the
  fail-closed fence \`android-unidentified:<serial>\`. \`usb_control_allowed\` also needs device support on.
- iOS (\`physical_ios/mod.rs\`): \`DevicePolicy.auto_usb\`; \`set_usb_control_default\` (set by the device service);
  \`prefer_usb\` keeps one entry per UDID, the USB one; \`apply_usb_control_default\` after each discovery pass grants USB
  devices the default allows and ends an automatic control whose device left USB (epoch bump, leases and live touches
  revoked, sidecar revoke, HID release). A person's Disable/Enable clears \`auto_usb\`, so discovery never changes it
  again; pauses are never touched. \`DeviceService::set_physical_ios_control\` (route and remote Settings), serialised by
  \`ios_control_lock\`: Disable records the key in memory, applies it on the phone, then saves (failure: \`settings_failed\`,
  the phone stays read-only); Enable is saved first under \`config_save_lock\` and only then changes memory and the phone.
- Android (\`device/mod.rs\`): \`settle_android_grants\` runs at the end of every discovery pass (\`refresh\`: list, open,
  close, shutdown), one at a time: it ends the engine control of grants discovery dropped (queue cleared only after
  delivery), resolves identity fences, re-reads granted phones' hardware serial (another phone behind the same adb serial:
  grant revoked, lease ended, the new identity saved as revoked until a person enables it), and grants USB phones
  (\`android_adb::is_usb_serial\`; hub rows carry no transport) only after their hardware serial was read, when neither
  key is revoked and no fence is set. A person's revoke records the phone's own keys (adb serial, its own hardware
  serial from its grant or the route, else a fence resolved by later reads) under the grant lock, ends the engine
  control, then saves; an Enable is saved first, then re-checks the revoke generation before it grants.
- CU audit cases: (1) before the first discovery pass nothing is granted; (2) one UDID on USB and Wi-Fi is the USB one;
  (3) leaving USB ends the automatic control and its lease at once on any discovery pass; (4) a poll that misses a device
  never undoes a person's Disable or a pause; (5) the hardware serial of an automatic Android grant is recorded and
  re-checked.
- Tests: \`physical_ios::tests::usb_control_default_follows_discovery_and_never_undoes_a_person\`,
  \`without_a_usb_default_devices_start_read_only\`, \`device::physical_control_tests::*\` (10),
  \`physical_ios_wiring_tests::physical_ios_usb_default_and_saved_disable_survive_restart\`,
  \`physical_ios_enable_whose_save_fails_keeps_a_revoked_phone_read_only\`, \`config::tests::usb_control_defaults_on_and_revokes_persist\`.
- Red first: the first five Android tests failed on goat2 (\`Some(Some(false))\` for a USB phone, no hardware serial); the
  five tests added for C-gate R1 failed against the R1-input code (5 FAILED). The iOS service test, the config test and the
  R2 fence test were written with the code they test.
- Older tests of a person's grant/revoke (\`android_control_tests\` 2, \`android_routes\` 2, \`physical_ios_wiring_tests\` 4,
  host-core \`phone_policy_tests\` 3) start from \`test_support::usb_control_default_off\` (a saved config with the default off),
  assertions unchanged; host-core \`fresh_default_config_readies_virtual_devices_and_usb_physical_phones\` now expects USB
  phones ready (owner 2026-12-09). Test builds (\`cfg(test)\` or \`test-support\`) never call a real adb for the hardware serial.

### C-gate (codex gpt-6.1-terra xhigh, two rounds)

- R1 BLOCK 4 P1 (Enable published before its save; revokes keyed by adb serial only; drop-revocation only on list;
  grants made before identity known). Fixed in \`5a46355b11\` with five red-first tests.
- R2 BLOCK 2 P1 (a revoke took another phone's identity / dropped the fence when unreadable; a changed identity was
  re-granted next pass) + 2 P2 (counter leak on cancellation; pending revokes taken before delivery). Fixed in
  \`de2ed4d9cc\` (persisted fence, own identity only, changed identity saved as revoked, queue cleared after delivery)
  without a third round (repo rule: at most two). Open P2 (fix forward): Android \`android_discovery_incomplete\` does not
  retain rows like \`incomplete_platforms\`; adb \`getprop\` per granted phone per discovery pass is not measured.

### Verification (Linux x86_64 lane machine, head \`de2ed4d9cc\`, before this devlog commit)

- \`cargo test -p goat2-host-device --features test-support\`: 278 passed, 0 failed (1 ignored).
- \`cargo test -p goat2-host-core --lib\`: 1468 passed, 0 failed (3 ignored).
- \`cargo test -p goat2-host --test remote_devices\`: 12 passed.
- \`cargo clippy -p goat2-host-device -p goat2-host-core --all-targets --features goat2-host-device/test-support -- -D warnings\`: clean.
- \`cargo check --workspace --all-targets\`: exit 0 (on \`34dcdcbc42\`; later commits touch only goat2-host-device internals and tests).
- \`pnpm exec vitest run src/v1/seam/goat2/device src/settings\` (apps/web): 80 files, 643 passed (on \`2c16f84544\`, no web change after).
- \`pnpm exec playwright test e2e/device-settings-agent-access.spec.ts\`: 2 passed (light, dark); after-shots checked by eye.
- \`pnpm -r typecheck\`, \`pnpm check:ratchets\` (host-core-src-lines 170242 / 170313, file-lines-over-1000 9 / 9),
  \`node scripts/check-discipline.ts origin/goat2 HEAD\` (0 findings), v1-lift check (0 problems): all exit 0.

NOT RUN: a real USB iPhone or Android phone (identity reads, lock fail-closed with real hardware); macOS and Windows runs;
full CI; the mobile app (no mobile change).
