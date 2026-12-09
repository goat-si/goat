# 2026-12-09 Remote Devices and Computer Use over Pen 2: host opt-in, live video and control (plan)

Status: **P + A only** (plan and audit). No implementation in this entry. Base \`origin/goat2\` @ \`6fcd7280ae\`.
Class: **C4** (remote control of screens and phones, permissions, wire contracts, persisted settings).

## 1. Owner directive (2026-12-09)

1. A thread on another machine shows that machine's devices (simulators, emulators, physical phones) **live, and
   a person can steer them**, from Desktop, Web and Mobile. The dead end "Live video and control stay there; open this
   thread on <machine>" (\`apps/web/src/i18n/translations/en/deviceUi.json:53\`) goes away.
2. **Each host opts in explicitly** before its devices and its Computer Use desktop (#4146) can be watched or
   controlled from another machine over Pen 2.
3. Also: the Settings > Devices OFF->ON footgun, physical **USB** phones \`allowControl\` default ON (with every
   existing guard kept), and a parity audit of remote Browser / Desktop live view and control against the same opt-in
   and the same Pen 2 frame/input transport.

## 2. What origin/goat2 has today (audit)

### 2.1 Devices across Pen 2

| Piece | Where | State |
|---|---|---|
| Remote Device tab | \`apps/web/src/v1/seam/goat2/device/RemoteDeviceView.tsx:1-4,73-98\` | Polls \`device_settings {kind:"state"}\` every 5 s (\`REMOTE_DEVICE_TAB_POLL_MS\`, :17). Status only; says no stream crosses Pen 2. |
| Picker | \`apps/web/src/v1/seam/goat2/device/V1DeviceTab.tsx:3,14,35\` | Remote thread -> \`RemoteDeviceView\`, local -> \`DevicePanel\` (hub URLs on this host only). |
| One-shot relay (contracts) | \`crates/goat2-contracts/src/device_settings.rs:64-92\` (\`PhoneFrame\`, \`PhoneInput\`), :94-136 \`PhoneRelayInput\` (tap, swipe, pressKey, button, releaseHid; 0..=10000 coords), :179-204 \`PhoneRelayFrame\` | Landed in #4633 (\`542abc26aa\`). **No client sends it** (\`rg phoneFrame apps packages\` finds only generated types). |
| Relay capability | \`crates/goat2-host-peer/src/peer.rs:206\` \`ui_remote_settings.devices.phone_relay/1\`; surface gate \`crates/goat2-host-core/src/mcp/remote_dispatch/ui_panel.rs:386,738\` | Sending host refuses \`remote_outdated\` for an older owner. |
| Relay trust | \`crates/goat2-host-peer/src/remote_settings.rs:385-392\` (\`needs_thread_control\`) + \`UiSettings\` = \`ManageSettings\` | Full Peer role with ControlThreads. **No per-host opt-in.** |
| Owner relay | \`crates/goat2-host-device/src/device/phone_relay.rs:503-576\` (frame), :580-676 (input) | Physical iOS: screenshot, lock/unknown -> withheld. Android: \`dumpsys window\` before and after \`screencap\`, secure/unknown -> withheld. Simulator: hub screenshot, no secure signal. Input to physical iOS uses \`RELAY_OWNER = "operator"\` (:56, :598), i.e. **operator rights that bypass \`allowControl\`**; physical Android input refused \`unsupported\` (:609-616). JPEG re-encode, 4 MiB cap (:25). |
| Owner command | \`crates/goat2-host-core/src/core/commands/device_settings.rs:86-98\` | Runs the relay. |

**Finding F1 (security, existing):** \`phoneInput\` is live on goat2: any full Peer with ControlThreads can drive a
physical iPhone as operator, with no opt-in on the phone's host. No UI sends it yet, so nobody uses it; the opt-in gate
(S2) must cover it before S5 makes it reachable.

### 2.2 Browser / Desktop live view across Pen 2 (the transport to reuse)

| Piece | Where |
|---|---|
| Client frames | \`crates/goat2-contracts/src/subscribe/client_frame_machines.rs:452-518\` \`SubscribePreviewFrames {machine?, surface?, tabId?, bundleId?, target?, maxWidth 16..960, frameIntervalMs 100..60000}\`; :521-603 \`LiveViewTakeControl\` / \`LiveViewReleaseControl\` / \`LiveViewInput\` (each with \`machine?\`) |
| Frame event | \`crates/goat2-contracts/src/preview_frames.rs:82-125\` \`PreviewFrameEvent::Frame {seq, width<=960, height<=4096, mime, data (<=256 KiB decoded)}\`; \`PreviewFrameNoPicture\` :37-47 (\`Private\`, \`Paused\`, \`Stopped\`, ...); \`PreviewFrameSurface {Desktop, Browser}\` :27-31 |
| Home host relay | \`crates/goat2-host-ws/src/ws/remote_panel/stream.rs:513-606\` (subscribe), :608-705 (take/release/input -> \`route_remote_live_view_control\`) |
| Owner side | \`crates/goat2-host-ws/src/ws/peer/panel_stream.rs:252-290\` (subscribe: \`panel_peer_allowed\` = ControlThreads + device id, \`validate_peer_thread_cwd\` Read, viewer slot), :293-360 (take/release/input: must watch the same thread+surface, cwd Write, auth re-checked after await), :660-690 (latest-only \`Body::PreviewFrame\` slot, gate-cancel before write), :729 (1 s keepalive, \`PREVIEW_KEEPALIVE\` \`peer/panel.rs:227\`) |
| Caps | \`crates/goat2-host-ws/src/ws/mod.rs:203-207\` \`MAX_PREVIEW_SUBS_PER_CONNECTION = 4\`, \`MAX_PREVIEW_SUBS_PER_HOST = 16\`; browser 4 fps default / 10 fps max (\`crates/goat2-host-screen/src/screen/live_frames.rs:43-45\`); desktop min 500 ms (\`ViewerAsk::clamped\`, \`crates/goat2-host-cua/src/cua/live_frames/mod.rs:121\`) |
| Host status | \`crates/goat2-contracts/src/subscribe/host_frame_status.rs:388\` \`remotePreview\`, :274 \`remoteComputerUse\`, :278 \`remoteDevices\`; set in \`crates/goat2-host-ws/src/ws/feeds_status.rs:327-363\` |
| Web | \`apps/web/src/v1/seam/goat2/browser/RemoteBrowserLiveView.tsx\` (view only, \`machine\` passed), \`preview-sessions/livePictureSource.ts:114-191\` (\`machine\` supported); \`PreviewSessionPicture.tsx:246-252\` \`liveControlTarget\` has **no \`machine\`**, so remote take-control is not wired in the web UI even though the hosts relay it. |
| Mobile (paired phone socket) | \`crates/goat2-host-ws/src/ws/phone.rs:95-137\` \`MobileLiveView\` from env \`GOAT2_MOBILE_LIVE_VIEW\` (default \`BrowserView\`; \`Full\` admits desktop and take control); policy :1366-1369 \`orchestration:operate\`. Mobile device previews (\`apps/mobile/src/features/devices/*\`) use the connected host's hub only. |

**Finding F2 (policy gap, existing):** remote Desktop (computer use) and Browser live view and takeover already
cross Pen 2 under ControlThreads trust alone, with no per-host opt-in. #4146 asks for one. Mobile's only gate is a
process env var.

### 2.3 Settings and agent access

- Footgun: \`DeviceSettingsScreen.tsx:479\`: OFF sends \`{enableDeviceSupport:false, enableAgentDeviceAccess:false}\`,
  ON sends \`{enableDeviceSupport:true, onboardingCompleted:true}\`, so agent access stays off after OFF->ON. The
  host already denies agents while support is off (\`crates/goat2-host-device/src/device/mod.rs:906-909\`
  \`agent_access_allowed_for = enable_device_support && config_allows_project\`), so clearing agent access on OFF
  buys nothing. The agent row sits at :571, below the platform, physical-device and per-device rows (:480-570).
- **Finding F3 (bug):** \`crates/goat2-host-core/src/mcp/device_dispatch.rs:54-72,174-182,212-224\`: a calling
  thread with **no registered project** (\`resolve_caller_project\` -> \`None\`: projectless thread, archived card,
  or a remote-launched thread whose project is unknown on that host) is refused \`device_access_disabled\` whatever
  the host setting says, with a message telling the person to flip a switch that is already on.
- Config: \`crates/goat2-host-device/src/device/config.rs:24-54\` (support and agent access default true, parse
  failure fails closed :57-81).

### 2.4 Physical phone control defaults

- iOS: \`crates/goat2-host-device/src/physical_ios/mod.rs:343-346\` \`DevicePolicy {allow_control, paused}\`
  default false; in-memory \`policies\` (:363, :530-537); \`set_control_mode\` :1417-1452 (revoke bumps the epoch,
  revokes leases, releases HID).
- Android: \`crates/goat2-host-device/src/device/mod.rs:196-206\` \`android_control_grants\` (in memory; restart,
  adb disconnect, device support off revoke all), overlay :3406-3418, operator route
  \`android_routes.rs:353-410\`.
- Kept guards: lock/unknown lock fail closed (\`PhysicalIosError::DeviceLocked\` / \`LockStateUnknown\`,
  \`physical_ios/mod.rs:107-124\`), \`blockSensitiveApps\` (\`config.rs:36-38\`, \`physical_ios/mod.rs:522-529\`),
  per-device pause and \`emergency_stop_physical_sessions\` (\`device/mod.rs:3124\`).

### 2.5 #4146

Open. \`HostSettings.computer_use_enabled\` defaults true (\`crates/goat2-contracts/src/settings.rs:379-385\`) and a
full-access agent can flip it through \`environment.settings_update\` (\`crates/goat2-host-core/src/control/tests.rs:957-973\`).
The issue asks for a per-host opt-in, a defined remote authority, a migration that keeps existing authorized
installs, and revocation.

## 3. Decisions (owner sign-off needed on D1-D4; D5-D7 are proposed defaults)

- **D1 Opt-in model.** New persisted host setting \`remoteLiveAccess\` (in \`HostSettings\`), one level per surface:

  | key | values | default (fresh install) | default (existing install, migration) |
  |---|---|---|---|
  | \`devices\` | \`off\` / \`view\` / \`control\` | \`off\` | \`off\` (nothing reached it from a UI before) |
  | \`desktop\` (Computer Use) | \`off\` / \`view\` / \`control\` | \`off\` | **owner picks**: \`off\` (fail closed, #4146) or \`control\` (keep today's behaviour) |
  | \`browser\` (GOAT browser tabs) | \`off\` / \`view\` / \`control\` | \`control\` | \`control\` (today's behaviour; a person's tab is lower risk than the whole desktop) |

  Recommendation: desktop \`off\` on both (matches #4146; the person turns it on once per host and sees why).
  \`view\` admits \`SubscribePreviewFrames\` / \`phoneFrame\`; \`control\` also admits take/release/input and
  \`phoneInput\`. The level is checked on the **owning host**, never on the viewer's host.
- **D2 Who may change it.** Raising a level (\`off\`->\`view\`->\`control\`) is **person-origin only**: the host's
  own UI, or a full-Peer remote Settings page (\`ManageSettings\` + ControlThreads, new capability
  \`ui_remote_settings.live_access/1\`). **Agents never**: \`environment.settings_update\` / MCP refuse the key for
  every caller including full-access, and it is not agent-accessible. Workers, voters and phones (Phone role) cannot
  raise it. **Lowering is allowed from any person-origin surface** (including a paired phone with \`settings:write\`)
  and takes effect at once (S2 revocation). This follows the 2026-12-07 "Remote machines" rule (remote by default under
  the same trust as starting a thread there); the alternative, local-only raise, would block headless servers (Mac
  mini) and needs that rule's written reason.
- **D3 #4146 \`computer_use_enabled\`.** Same authority as D2 for **turning it on** (person-origin only, agents
  refused), migration keeps existing \`true\` values; fresh **server** (headless) installs default \`false\`, desktop
  app installs keep \`true\` (Lane MF data point). Owner confirms the server/desktop split.
- **D4 Mobile env.** \`GOAT2_MOBILE_LIVE_VIEW\` becomes an upper bound for development (\`off\` still wins); the
  persisted \`remoteLiveAccess\` decides for paired phones too (a paired phone is "remote" to the host). Default
  behaviour today (browser view only) is kept by \`browser: control\` + \`desktop: off\` only if paired phones keep
  needing \`orchestration:operate\` for control.
- **D5 Transport.** Continuous device video rides the existing preview path (\`subscribe_preview_frames\` on
  \`/mesh/panel_stream\`) with a new surface \`device\`, so viewer caps, latest-only slots, gate-cancel, keepalive,
  takeover leases and revocation are shared. The one-shot \`phoneFrame\` stays as the fallback for an owner that
  advertises \`phone_relay/1\` but not \`device_preview/1\` (polled at 1 fps max, only while visible).
- **D6 Person vs agent on a device.** A person's take-control on a device pauses that device's agent session the
  way the local Device panel's takeover does (wait-auth/paused state published in \`DeviceServiceState\`); release
  restores it. Person input never needs the device's \`allowControl\` (that grant is for agents) but always needs
  \`remoteLiveAccess.devices == control\` on the owner and passes the lock/secure gates.
- **D7 USB default ON.** Physical phones on **USB** start with agent \`allowControl = true\`; Wi-Fi transports stay
  read-only until granted. A person's Disable/Revoke is **persisted** (\`device/config.json\`) so a restart, a
  replug or a re-discovery never turns it back on.

## 4. Security invariants (every slice keeps these; reviewers check each)

1. **Owner decides.** Every remote view/control request is admitted on the owning host by
   \`remoteLiveAccess[surface]\` **and** the existing peer trust (\`panel_peer_allowed\`: ControlThreads + Pen-proved
   device id; \`UiSettings\` also ManageSettings). A viewer-side flag never grants anything.
2. **Revocation is immediate.** Lowering a level, revoking a peer, losing ControlThreads, device support OFF, the
   host's emergency stop or Stop/Private ends affected subscriptions (\`NoPicture\` \`Stopped\`/\`Private\` is written
   before any queued frame) and releases takeover leases (HID released) within one write; tested.
3. **No pixels while locked or secure.** Physical iOS: \`DeviceLocked\` / \`LockStateUnknown\` -> \`NoPicture\` with
   reason, no data. Android: \`screencap\` as shell user plus before/after \`dumpsys\`; unknown withholds. Same for
   input. iOS Simulator: no signal, documented (as #4633).
4. **blockSensitiveApps** applies to remote person input exactly as local (blocked bundle -> refused), and to
   frames when the foreground bundle is blocked (\`NoPicture\` \`appNotApproved\`).
5. **Agents never reach** take/release/input or the opt-in key (closed allowlists: \`remote_panel.rs\`
   \`ALLOWED_PANEL_TYPES\` stays UI-only, MCP \`environment.settings_update\` denies \`remoteLiveAccess\`).
6. **Bounded.** Frames: <= 960 px wide, <= 256 KiB, device interval >= 100 ms (simulator/emulator), >= 200 ms
   (physical iOS), >= 500 ms (physical Android, two \`dumpsys\` per frame); latest-only per subscription (no frame
   queue). Viewers: existing 4 per connection / 16 per host, plus **one capture loop per device** shared by its
   viewers. Input: one in-flight per lease, bounded queue (\`LiveViewControlQueue\`), <= 30 events/s per lease,
   swipe <= 5 s, text <= \`LiveViewInputText\` limit; overflow refused \`rate_limited\`, never queued unbounded.
   Takeover lease idles out after 120 s without input and on viewer disconnect / keepalive silence.
7. **Nothing secret crosses.** Frame data is a re-encoded JPEG without metadata; only that field skips the peer
   secret filter (as #4633 :4); no device names beyond what \`DeviceSummary\` already sends; logs carry no frames.
8. **Older peers fail closed:** \`remote_outdated\` before dialing a peer without the capability; an older owner
   never receives \`surface: "device"\` or the new input variant.
9. **Persisted state fails closed:** unreadable \`settings.json\` -> \`remoteLiveAccess\` all \`off\`; unreadable
   revoke list -> every physical phone read-only.

## 5. Contract and protocol changes

All additive, behind capabilities, closed (\`deny_unknown_fields\`), with golden fixtures and \`GOAT2_CONTRACTS_BLESS\`.

1. \`crates/goat2-contracts/src/settings.rs\`: \`HostSettings.remote_live_access: RemoteLiveAccess
   {devices, desktop, browser: RemoteLiveLevel}\` (\`RemoteLiveLevel = off|view|control\`), serde defaults per D1,
   \`HostSettingsPatch\` field; validator refuses agent callers (S2).
2. \`crates/goat2-contracts/src/preview_frames.rs\`: \`PreviewFrameSurface::Device\`; new \`PreviewDeviceTarget
   {hostId?: string(1..256), deviceId: string(1..256)}\`; \`SubscribePreviewFrames\`, \`LiveViewTakeControl\`,
   \`LiveViewReleaseControl\`, \`LiveViewInput\` gain optional \`device: PreviewDeviceTarget\` (required iff
   \`surface == device\`, refused otherwise); \`LiveViewInputEvent::Phone { input: PhoneRelayInput }\` (valid only on
   \`device\`); \`PreviewFrameNoPicture\` gains \`DeviceLocked\`, \`SecureScreen\`, \`RemoteAccessOff\`.
   \`PreviewFrameEvent::Frame\` reused (width <= 960).
3. \`crates/goat2-host-peer/src/peer.rs\`: \`MESH_CAP_UI_REMOTE_DEVICE_PREVIEW = "ui_remote_panels.device_preview/1"\`
   (device surface on the panel stream), \`MESH_CAP_UI_REMOTE_LIVE_ACCESS = "ui_remote_settings.live_access/1"\`
   (read/write the opt-in remotely). Handshake flags in \`remote_dispatch/peer_handshake.rs\` and \`remote_dispatch.rs:233-237\`.
4. \`host_frame_status.rs\`: \`remoteDevicePreview: bool\` (this host relays device live view), \`remoteLiveAccess:
   RemoteLiveAccess\` (this host's own levels, for its Settings page). Per-peer levels reach the viewer through the
   owner's answer (\`NoPicture RemoteAccessOff\` / \`not_allowed reason=remote_live_access_off\`), so the UI can say
   "Turn on remote control in <machine>'s Settings".
5. Phone socket (\`ws/phone.rs\`): \`MobileLiveView\` capabilities add \`device_preview_frames\` /
   \`device_live_view_control\` when the persisted level allows.

## 6. Slices (parallel where marked)

Dependency graph: **S1** -> {S2, S3, S4, S7, S8} in parallel -> {S5, S6, S9} -> S10. S11, S12 and S13 are independent of S1.

| Slice | Title | Class | Files (main) | Depends |
|---|---|---|---|---|
| S1 | Contracts + capabilities + host settings field | C4 | \`goat2-contracts\` settings.rs, preview_frames.rs, client_frame_machines.rs, host_frame_status.rs, codegen.rs, fixtures; \`goat2-host-peer\` peer.rs | - |
| S2 | Owner-side opt-in enforcement + revocation (all surfaces, incl. existing \`phoneFrame\`/\`phoneInput\`) | C4 | \`goat2-host-ws\` peer/panel_stream.rs, peer/mod.rs, live_view_control.rs, phone.rs; \`goat2-host-core\` core/commands/device_settings.rs, ws/remote_settings.rs, control (settings_update deny) | S1 |
| S3 | Device live frames hub + takeover on the owner | C4 | new \`goat2-host-device/src/device/live_frames.rs\`, phone_relay.rs (shared gates), mod.rs (pause/resume on person takeover); \`goat2-host-ws\` preview.rs, panel_stream.rs (device surface) | S1 |
| S4 | Home host relay for the device surface | C3 | \`goat2-host-ws\` remote_panel/stream.rs (subscribe/take/release/input with \`device\`, \`remote_outdated\`), feeds_status.rs (\`remoteDevicePreview\`) | S1 |
| S5 | Web remote Device tab live + control | C3 | \`apps/web/.../device/RemoteDeviceView.tsx\` (+ new \`RemoteDeviceLive.tsx\`), \`preview-sessions/livePictureSource.ts\` (device target), \`host/client/watches.ts\`, i18n 7 locales | S3, S4 |
| S6 | Web remote Browser/Desktop take-control parity | C3 | \`PreviewSessionPicture.tsx:246-252\` (\`machine\` on \`liveControlTarget\`), \`RemoteBrowserLiveView.tsx\` (take/release/input), \`packages/v1/client-runtime/src/goat2/liveViewMethods.ts\` | S2 |
| S7 | Settings UI: "Remote access from other machines" (local + remote host) | C3 | new \`apps/web/.../settings/RemoteLiveAccessSection.tsx\` used by Devices and Computer use pages; remote write through \`ui_remote_settings.live_access/1\` | S1, S2 |
| S8 | Mobile: remote device + desktop live/control | C3 | \`packages/goat2-client\` (watchCommands.ts, remoteCaps.ts, hostStatusFlags.ts), \`apps/mobile/src/features/devices/\` (new \`RemoteDevicePreview.tsx\`), \`features/browser/useGoat2LiveView.ts\` (device surface) | S3, S4 |
| S9 | Remote "why" surfaces | C2 | RemoteDeviceView/Browser/Desktop show \`remote_live_access_off\` with the machine name and a link to that machine's Settings page | S5, S6 |
| S10 | #4146: computer use enable authority + server default | C4 | \`goat2-contracts\` settings.rs (server default), \`goat2-host-core\` control (deny agent raise), migration test | S2 |
| S11 | Settings > Devices footgun | C2 | \`DeviceSettingsScreen.tsx:479,571\`, \`devicesSettingsPage.test.tsx\` | - |
| S12 | Physical USB phones \`allowControl\` default ON + persisted revoke | C4 | \`goat2-host-device\` config.rs, physical_ios/mod.rs:343-346,530-537,1417-1452, device/mod.rs:196-206,1750-1810,3406-3418, android_routes.rs | - |
| S13 | Projectless-thread \`device_access_disabled\` fix | C2 | \`goat2-host-core/src/mcp/device_dispatch.rs:54-72,174-182,212-224\` | - |

### S1 Contracts (C4)
- Types in §5.1-5.4; \`RemoteLiveLevel::allows_view/allows_control\`; \`PreviewDeviceTarget\` validation (same
  \`validate_udid\` shape as \`operations::validate_udid\`).
- \`SubscribePreviewFrames\` deserializer refuses \`device\` without \`surface: device\` and vice versa; \`LiveViewInputEvent::Phone\` refused on other surfaces (contract test).
- Proof: \`cargo test -p goat2-contracts\` (fixtures for every new shape, old fixtures still decode),
  \`GOAT2_CONTRACTS_BLESS=1\` then plain run; \`pnpm -r typecheck\`.

### S2 Owner-side opt-in enforcement (C4)
- One helper \`remote_live_allowed(host, surface, need: View|Control) -> Result<(), CommandError>\` in
  \`goat2-host-ws/src/ws/peer/mod.rs\`, called in \`panel_stream.rs:252\` (subscribe, View), :293/:344 (take/input,
  Control; re-checked after each await like :315), and in \`core/commands/device_settings.rs:86-98\` (\`PhoneFrame\` View,
  \`PhoneInput\` Control, refusal reason \`remote_live_access_off\`).
- Watch \`HostSettings\` changes in the panel stream loop (beside \`members.changed()\` :96): a lowered level drops the
  affected subs, writes \`NoPicture RemoteAccessOff\`, calls \`revoke_all_thread_tokens\` / \`revoke_and_rotate\`.
- Phone socket: \`MobileLiveView::admits\` (:123-137) also consults the persisted level (D4).
- \`environment.settings_update\` (control) refuses \`remoteLiveAccess\` for agent callers; \`ui_remote_settings\` admits it
  only with \`live_access/1\`, ManageSettings + ControlThreads, person-origin.
- Tests (two-host, \`crates/goat2-host/tests/remote_live_access.rs\`): each surface x each level x
  {subscribe, take, input, phoneFrame, phoneInput}; lowering mid-stream ends the stream and lease (proves HID
  release); agent caller cannot raise; worker/voter/phone cannot raise; unreadable settings -> off.

### S3 Device live frames + takeover on the owner (C4)
- \`DeviceLiveFrames\` hub: one capture task per \`(hostId, deviceId)\` while >= 1 viewer; per-source interval floor
  (§4.6), each viewer gets latest-only via the existing preview slot; frames re-encoded to JPEG <= 960 px / 256 KiB
  (reuse \`phone_relay::reencode_frame\`, add downscale). Sources: simulator/emulator from the hub's MJPEG
  (\`device/mjpeg.rs\`) when available, else hub screenshot; physical iOS \`screenshot_png\` (serialised by
  \`screenshot_lock\`); physical Android \`screencap\` with the before/after \`dumpsys\` check.
- Secure/lock -> \`NoPicture DeviceLocked | SecureScreen\` (no data), re-checked every frame.
- Takeover: \`LiveViewTakeControl{surface: device}\` -> operator lease on that device (physical iOS
  \`ControlLockTable\`; hub devices: a person lease in \`DeviceService\`), agent session marked paused for the lease;
  \`LiveViewInput{Phone}\` -> \`relay_phone_input\` internals (refactored to take the lease), Control level + lock gates +
  blockSensitiveApps; physical Android person input enabled here through the same lease (today :609-616 refuses).
  Release / disconnect / revoke / idle -> \`releaseHid\`, agent resumed.
- Tests: frame hub shares one capture across 3 viewers; interval floors; secure-state toggling mid-stream never emits
  a frame while secure (fake probe); lease release on viewer drop; input rate limit; Android input path.
  Follows the "fake child + short deadline" rule (wait for the fake hub to prove it started).

### S4 Home host relay (C3)
- \`remote_panel/stream.rs:513-705\`: forward \`surface: device\` + \`device\` only to a peer advertising
  \`device_preview/1\`, else \`remote_outdated\` before dialing; key the control route by \`(node, thread, surface, device)\`.
- \`feeds_status.rs\`: \`remoteDevicePreview: true\`.
- Tests: \`crates/goat2-host/tests/remote_devices.rs\` additions (subscribe relayed, older owner refused, lease
  released when the viewer's socket closes).

### S5 Web remote Device tab (C3, UI: DESIGN.md + design-system.md first)
- \`RemoteDeviceView\` lists sessions as today, and for each device a live picture through
  \`useLiveDesktopFrame\` with \`{surface:"device", device, machine}\`; "Take control" / "Give back" chips; pointer ->
  tap/swipe in 0..10000 coordinates, keys (Escape included), Home/Back/App switcher buttons, \`releaseHid\` on blur.
- Owner with only \`phone_relay/1\`: poll \`phoneFrame\` at <= 1 fps while visible, input through \`phoneInput\`.
- Locked/secure/off states say why (\`deviceUi.remoteLocked\`, \`remoteSecure\`, \`remoteAccessOff\`), never blank.
- Replace \`deviceUi.remoteIntro\` copy in all locales; remove the dead end.
- Proof: \`pnpm --filter web test device\`, typecheck, ratchets, Playwright run against a two-host fake, before/after
  screenshots.

### S6 Web remote Browser/Desktop take-control parity (C3)
- \`PreviewSessionPicture.tsx:246-252\`: include \`machine\` for remote cards (hosts already relay it); \`RemoteBrowserLiveView\`
  gains the same take/release/input as the local live view. Owner level \`view\` -> controls hidden with the reason.

### S7 Settings UI for the opt-in (C3)
- One section "Remote access from other machines" with three rows (Devices, Computer use, Browser), each
  Off/View/Control, on Settings > Devices and Settings > Computer use (local and remote-machine variants).
  Placed at the top of each page, under the main on/off switch. Raising shows one confirm line naming what becomes
  reachable; lowering applies at once.

### S8 Mobile (C3, PR boots \`GOAT Dev iPhone\` and attaches a simulator screenshot per AGENTS.md §8)
- goat2-client: \`watchPreviewFrames\` accepts \`device\` + \`machine\`; caps from host status.
- \`RemoteDevicePreview.tsx\` mirrors \`PhysicalIosDevicePreview\` UX with frames from the preview feed; take control
  through \`liveViewControlQueue.ts\`.

### S9 "Why" surfaces (C2)
- Every refusal \`remote_live_access_off\` renders "<machine> has not allowed remote <view|control> of <surface>. Turn it
  on in <machine>'s Settings > <page>." with a link that opens that machine's Settings page (remote settings exists).

### S10 #4146 (C4)
- Server installs (no desktop app, \`GOAT2_SERVER\`/headless detection already used by the CUA driver path) default
  \`computer_use_enabled = false\` **only when settings.json has no value**; existing files keep their value.
- Agent callers cannot set \`computer_use_enabled: true\` (refused \`person_required\`); setting it false stays allowed.
- Tests: migration (absent -> server false / desktop true; explicit true kept), agent raise refused, person raise allowed.

### S11 Settings > Devices footgun (C2)
- \`DeviceSettingsScreen.tsx:479\`: OFF sends only \`{enableDeviceSupport:false}\` (host already denies agents while
  support is off, \`device/mod.rs:906-909\`), so ON restores the person's prior agent setting. Existing installs where
  OFF already cleared it: ON shows the agent row inline with a one-tap "Allow agents too" when \`agentAccessEnabled\` is
  false.
- Move \`agent-device-access\` (:571) directly under \`device-support\` (:477-479), above platform rows.
- Test: OFF->ON keeps agent access; row order; no \`enableAgentDeviceAccess\` in the OFF request.

### S12 Physical USB phones allowControl default ON (C4)
- \`PersistedDeviceConfig\` gains \`physical_control_revoked: BTreeSet<PhysicalDeviceKey>\` (\`ios:<udid>\`,
  \`android:<hardware serial>\` or \`android-adb:<serial>\` when unknown); parse failure -> treat **all** as revoked.
- iOS: on discovery, a USB device (\`wifi_host.is_none()\`) not in the revoked set gets \`allow_control = true\` via
  \`set_control_mode\`; Wi-Fi stays false. Android: a USB transport (serial not \`host:port\`) not revoked gets a grant on
  discovery with its hardware serial; Wi-Fi stays read-only.
- Disable/Revoke writes the key before revoking leases (persist first, then act); Enable removes it.
- Unchanged: lock fail-closed, blockSensitiveApps, per-device pause, emergency stop (which also does not clear
  \`allowControl\`, matching today), agent device access setting still required.
- Tests: fresh USB iPhone/Android -> allowControl true; Wi-Fi -> false; revoke survives restart and replug; corrupt
  config -> all read-only; emergency stop still halts.

### S13 Projectless threads (C2)
- \`resolve_caller_project == None\` -> use the host default (\`agent_access_allowed_for(None)\`), not a hard refusal;
  archived cards stay refused with a distinct reason \`thread_archived\`. Message text names the real cause.
- Test: projectless thread allowed when the host default is on, refused when off; archived refused.

## 7. Verification floor (per slice, before its PR)

- Rust: \`cargo test -p <touched crates>\` + the two-host suites (\`goat2-host --test remote_devices\`,
  \`--test remote_live_access\`, \`--test remote_thread_view\`, \`--test phone_live_view\`), \`cargo fmt --check\`,
  \`cargo clippy -p <crates>\`. Contracts: bless + plain run.
- TS: \`pnpm -r typecheck\`, \`pnpm check:ratchets\`, affected vitest suites; web/mobile UI with screenshots.
- Live: one two-machine mesh run (Mac with simulator + USB iPhone, Linux/Mac viewer): view, take, input, lock the
  iPhone mid-stream (picture withheld), lower the level mid-stream (stream ends, HID released). Record in this devlog.

## 8. Audit (A-gate)

(filled after the Terra xhigh audit rounds)
