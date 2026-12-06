# Physical iOS and Android device preview

Opened 2026-12-07. Sources: the device UX gap ledger written for the coordinator thread on
2026-12-07 (audit baseline below) and a source reading of the thread preview stack at
`817e5d2b8b4` for the continuous live preview problem.

## Goal

A person plugs in a physical iPhone or Android phone (USB or Wi-Fi ADB) and, without editing the
phone's own settings:

- sees its screen as smooth live video in the device workspace and as a live, honestly labelled
  picture in the thread preview stack;
- turns control on or off from any surface that shows the phone, and every surface agrees within one
  round trip;
- can take over by touch or a global Escape at any time, and gets a clear read-only prompt instead of
  a broken panel;
- keeps the phone awake while it is open and unpaused, with the phone's original settings restored on
  pause, close, idle or disconnect;
- never has an agent silently grab the physical phone when it asked for "an iOS device".

## Baseline & Audit Evidence

- **Audit baseline:** `origin/goat2` at `6f6e72a9ca6f` (2026-12-07). Line numbers quoted from the
  ledger refer to that commit. This entry's baseline is `817e5d2b8b4`; the files below were
  re-located there, and the preview findings were re-read there.
- **Hardware (reported and observed by the coordinator thread, 2026-12-07):** iPhone 15 Pro Max
  (`iPhone16,2`, iOS 27.3 beta) wired over USB to a Mac running GOAT 2 Nightly `7af8b8f0d8a2`.
- **Keep-awake reference:** the public repository `minpeter/agent-iphone-experiments`
  (`src/agent_iphone/backend.py`, `src/agent_iphone/daemon.py`).
- **Audit coverage:** direct checks plus four parallel read-only audits (physical iOS; Android over
  USB, Wi-Fi and emulator; simulators, 3D and mobile companion; settings, HITL and agent loops).

| EV | Kind | Evidence |
|---|---|---|
| EV-1 | observed | `device.open` + `device.screenshot` on the physical iPhone return 1290x2796 PNGs, so CoreDevice RSD and the screen capture service work on iOS 27.3 beta. |
| EV-2 | reported | Settings -> Devices lists the iPhone as `Read-only` with only a `Manage` button; there is no control toggle. |
| EV-3 | reported | `Control: Off` in the device panel list did not change until a later `GET /devices` refreshed state. |
| EV-4 | reported | Opening the physical iPhone in the device panel stays on `Connecting video…` forever. |
| EV-5 | inferred (code) | Video framing mismatch, see GAP-1. |
| EV-6 | inferred (code) | Control-mode, pause and resume change the physical iOS service in memory only, see GAP-2. |
| EV-7 | inferred (code) | `keep_awake_active` in [idle.rs](../../../crates/goat2-host-device/src/physical_ios/idle.rs) is never set true; neither physical iOS nor Android keeps the screen awake. |
| EV-8 | inferred (reference) | The reference keeps iOS 27 awake with two parts: a power assertion (`PowerAssertionService`, `PreventUserIdleSystemSleep`, 300 s renewed every 120 s) and an `IndigoHIDService` button 0x0C press every 12 s, which resets the SpringBoard idle timer without opening the display service or hiding the software keyboard. |

### Gap ledger (audit baseline `6f6e72a9ca6f`)

Owner column: **A** = `goat2_opus_device_backend_keepawake`, **B** = `goat2_opus_device_web_mobile_ux`
(see Active Branches/SHAs).

| GAP | Sev | Area | Cause at audit baseline | Fix direction | Owner |
|---|---|---|---|---|---|
| GAP-1 | P0 | Physical iOS live video | The browser asks for `?format=annexb` and parses raw Annex-B only; the sidecar drops the query; the bridge defaults to GHEV-wrapped `hvcc` (length-prefixed NALUs, no start codes), so every frame is dropped. JSON error text frames are ignored and one transient close stops the stream for good. | Forward a validated `format` through `stream_proxy.rs` -> `sidecar.rs`; unwrap GHEV for both `hvcc` and `annexb` in the client; surface JSON errors (9022, locked, unsupported); reconnect with bounded backoff and on tab return. | A (proxy, sidecar) + B (client) |
| GAP-2 | P0 | Physical iOS control sync | `POST /control-mode`, `/pause`, `/resume` never update the device service's physical device list or broadcast, so `/api/device/state` stays stale (EV-3). | After every transition, even a partial failure after the policy flipped, sync the device service and broadcast. | A |
| GAP-3 | P0 | Physical iOS keep-awake | No power assertion or HID heartbeat (EV-7); the phone auto-locks mid-session and every action then fails closed. | Two-part keep-awake from EV-8 in `bridge_script.py` + `idle.rs` while connected and unpaused; stop on pause, close, idle, disconnect. | A |
| GAP-4 | P0 | Android keep-awake | Nothing in `android_adb.rs`, `actions_android.rs` or `serve_emu_idle.rs` keeps the screen on. | Per-serial guard: cache the original `stay_on_while_plugged_in` (and `screen_off_timeout` if used), set `stay_on_while_plugged_in=7` and wake on open, restore the exact original value on release, idle and shutdown. | A |
| GAP-5 | P0 | Control toggle UX | Settings rows show `Read-only` + `Manage`; the Manage modal can only turn control off after Wi-Fi pairing; the open workspace shows `Read-only · USB` + `Pause`. Only the device list has `Control: Off`. | `Control: On/Off` in the settings row, the workspace bar, the Manage modal (bound to the clicked device, Wi-Fi-only devices included) and the device list. | B |
| GAP-6 | P0 | Escape and touch takeover | The emergency stop coordinator only watches desktop control; touching a phone sends input without pausing the agent; a read-only touch gets a 403 that is treated as a disconnect and disables the rail buttons. | Include active phone sessions in the emergency stop; tell `control_disabled` apart from transport loss; show an inline "enable Control to interact" prompt. | B |
| GAP-7 | P0 | Agent `pick_device` safety | With `deviceId` omitted, `platform: "ios"` can pick the user's physical iPhone over a simulator (`pick_device` in [device_dispatch.rs](../../../crates/goat2-host-core/src/mcp/device_dispatch.rs)). | Prefer simulators and emulators when `deviceId` is omitted; use a physical phone only when it is named or unambiguously selected. | A |
| GAP-8 | P1 | Stale RSD tunnel, lock state | The bridge returns a cached RSD without a liveness check after unplug; `locked` comes from `PasswordProtected` instead of the real lock state. | Drop dead RSD, HID and display handles on transport error and retry once; read `get_lockstate()`, or report unknown. | A |
| GAP-9 | P1 | Orientation, input path, rail | Orientation is never forwarded (landscape touches land wrong); a full accessibility audit runs on every human tap; the rail lacks Lock/Wake, volume and app switcher and shows a red `Power off` on physical phones. | Forward orientation; fast-path the foreground check while keeping lock and call guards; add the physical buttons; show `Close / Disconnect` on physical phones. | A (orientation, input) + B (rail) |
| GAP-10 | P1 | Android pairing and parity | The pairing IP is not carried into the connect field; the physical control bar renders for iOS only; `blockSensitiveApps` reaches physical iOS only; unauthorized and offline ADB states are dropped. | Prefill the IP; physical Android status bar; propagate the safety setting; show ADB guidance. | A (ADB, safety) + B (UI) |
| GAP-11 | P1 | HITL `waitAuth` | `setState` during render in the device panel; a dismissed `waitAuth` cannot be reopened; iOS pause and resume are called for Android too; `waitAuth` is not routed to the composer dock or inbox. | Derived state; a reopen chip; branch by platform; route into the request dock. | B |
| GAP-12 | P1 | Setup diagnostics, i18n | Physical Apple shows a green `Ready` while disconnected; turning Wi-Fi off exits silently and USB is not polled; host failure detail and incomplete platforms are dropped; tools and ownership panels are English-only and show simulator tools on phones. | Real readiness badge; confirm Wi-Fi off and poll USB; show failure detail; localize; hide simulator-only tools on phones. | B |
| GAP-13 | P1 | 3D/2D viewport, mobile app | The duo viewport leaks WebGL2 contexts; the 3D trackpad always turns wheel into orbit; pointer rects are cached on pointer down and drift on resize; the mobile physical preview ignores POST errors and only taps; a missing summary defaults to `physical=false`, which offers shutdown. | Dispose the sink; scroll when over the screen; recompute the rect on move; surface errors; fail safe with `canShutdown=false`. | B |
| GAP-14 | P1 | Agent phone-use guidance | The agent prompt points at the `agent-device` CLI while physical iOS observe, act, wait-auth and stop-all-streams live on the HTTP proxy, with no recovery table for `sensor_conflict_9022`, `device_locked`, `stale_screen`, `control_disabled`, `device_paused`. | Recovery matrix and physical-vs-simulator guidance in `device/agent.rs` and `catalog/device.json`. | A |

Files named in the ledger, located at `817e5d2b8b4`:

- Physical iOS host: [bridge_script.py](../../../crates/goat2-host-device/src/physical_ios/bridge_script.py), [sidecar.rs](../../../crates/goat2-host-device/src/physical_ios/sidecar.rs), [stream_proxy.rs](../../../crates/goat2-host-device/src/physical_ios/stream_proxy.rs), [physical_ios/mod.rs](../../../crates/goat2-host-device/src/physical_ios/mod.rs), [idle.rs](../../../crates/goat2-host-device/src/physical_ios/idle.rs)
- Device service and Android: [device/mod.rs](../../../crates/goat2-host-device/src/device/mod.rs), [android_adb.rs](../../../crates/goat2-host-device/src/device/android_adb.rs), [actions_android.rs](../../../crates/goat2-host-device/src/device/actions_android.rs), [serve_emu_idle.rs](../../../crates/goat2-host-device/src/device/serve_emu_idle.rs), [agent.rs](../../../crates/goat2-host-device/src/device/agent.rs), [device.json](../../../crates/goat2-host-mcp-catalog/src/catalog/device.json)
- Web: [deviceStreamSession.ts](../../../apps/web/src/v1/components/device/deviceStreamSession.ts), [hevcStreamClient.ts](../../../apps/web/src/v1/seam/goat2/device/hevcStreamClient.ts), [DeviceWorkspace.tsx](../../../apps/web/src/v1/components/device/DeviceWorkspace.tsx), [DevicePanel.tsx](../../../apps/web/src/v1/components/device/DevicePanel.tsx), [DeviceControlsRail.tsx](../../../apps/web/src/v1/components/device/DeviceControlsRail.tsx), [DeviceDuoViewport.tsx](../../../apps/web/src/v1/components/device/DeviceDuoViewport.tsx), [DeviceSettingsScreen.tsx](../../../apps/web/src/v1/seam/goat2/device/DeviceSettingsScreen.tsx), [DeviceAuthModal.tsx](../../../apps/web/src/v1/seam/goat2/device/DeviceAuthModal.tsx), [ComputerUseEmergencyStopCoordinator.tsx](../../../apps/web/src/v1/seam/goat2/preview-sessions/ComputerUseEmergencyStopCoordinator.tsx)
- Mobile: [PhysicalIosDevicePreview.tsx](../../../apps/mobile/src/features/devices/PhysicalIosDevicePreview.tsx)

### Continuous live preview RCA (source reading at `817e5d2b8b4`)

Symptom: a phone card in the thread preview stack does not look live. It updates in visible steps,
can sit on an old picture with nothing saying it stopped, drops to "No preview" without a reason, and
on a thread whose only screen is a phone the header toggle that shows and hides the stack is missing.

The card is not a video stream. It is a chain of full screenshots fetched one after another, and the
surrounding UI was built for desktop and browser cards, so phone cards miss the stale, error, toggle
and stop handling those cards get. All of this is inferred from code; no device run was made for it.

1. **Polling, not streaming.** [PreviewSessionPicture.tsx:200](../../../apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionPicture.tsx:200)
   starts `useLiveDeviceFrame` for a visible, unstopped phone card. In
   [livePictureSource.ts:442](../../../apps/web/src/v1/seam/goat2/preview-sessions/livePictureSource.ts:442) the next
   screenshot is requested 1.5 s after the previous one finishes (`scheduleDevicePoll`, line 513), with a
   10 s timeout per request (line 444). The frame rate is therefore at most about 0.67 fps and falls
   further with capture time; a physical iPhone screenshot is a full 1290x2796 PNG (EV-1). A stalled
   request can leave an 11.5 s gap.
2. **No "not updating" marker for phones.** `useFrameStale` only receives desktop and browser frames
   ([PreviewSessionPicture.tsx:312](../../../apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionPicture.tsx:312)).
   The phone branch at line 518 renders the last blob with no stale badge, so a frozen picture looks live.
   It also forces a 9:16 box (line 521) whatever the real aspect, so a 1290x2796 iPhone is letterboxed.
3. **Errors become a silent placeholder.** A non-OK response or a thrown fetch only counts a failure;
   after three in a row the frame is cleared
   ([livePictureSource.ts:562](../../../apps/web/src/v1/seam/goat2/preview-sessions/livePictureSource.ts:562)).
   The response body (locked, control disabled, 9022) is never read, and the card falls through to the
   generic "No preview" placeholder.
4. **Remote phones never poll.** `useLiveDeviceFrame` only accepts a target whose `hostId` is unset or
   `"local"` ([livePictureSource.ts:671](../../../apps/web/src/v1/seam/goat2/preview-sessions/livePictureSource.ts:671)),
   so a phone attached to a linked host always shows the placeholder.
5. **Phone cards are invisible to the header controls.**
   [useComputerUseSessions.ts:495](../../../apps/web/src/v1/seam/goat2/preview-sessions/useComputerUseSessions.ts:495)
   builds cards from screen-tool activity only; phone cards are merged later, inside the stack itself
   ([PreviewSessionStack.tsx:763](../../../apps/web/src/v1/seam/goat2/preview-sessions/PreviewSessionStack.tsx:763)).
   [AgentScreenCardsToggle.tsx:9](../../../apps/web/src/v1/seam/goat2/preview-sessions/AgentScreenCardsToggle.tsx:9)
   reads only the first list, so on a phone-only thread `own` is empty and the toggle returns `null`
   (line 49): once the stack is hidden there is no control to show it again. Its stop-all button only
   covers desktop and browser sessions (line 31), and the emergency stop coordinator likewise reads only
   desktop control ([ComputerUseEmergencyStopCoordinator.tsx:10](../../../apps/web/src/v1/seam/goat2/preview-sessions/ComputerUseEmergencyStopCoordinator.tsx:10)),
   which is GAP-6 seen from the preview side.

Fix direction for lane B (proposed): feed the card from the same live stream as the workspace once
GAP-1 lands, or from smaller, faster thumbnails; give phone frames the stale marker and their real
aspect; read and show the error reason; include phone cards in the toggle, stop-all and emergency stop.
Remote phones need a host-proxied picture path before item 4 can change.

## Decisions

- 2026-12-07, coordinator: split the work into a backend lane (A) and a web/mobile lane (B), both Opus
  5.5 `$loop` leads, plus this docs lane. Owner assignment in the gap table follows the lane titles.
- 2026-12-07, coordinator: iOS keep-awake follows the two-part reference (EV-8); Android keep-awake
  must restore the phone's original settings.
- This entry treats the ledger as a baseline. A gap is closed only by a landed SHA plus a proof
  recorded below; a branch tip proves nothing.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip (observed 2026-12-07) |
|---|---|---|---|
| `goat2_opus_device_backend_keepawake` | Lead A, Opus 5.5 `$loop` | Physical iOS and Android video, keep-awake, control sync (backend) | `817e5d2b8b4` (= base, no commits yet) |
| `goat2_opus_device_web_mobile_ux` | Lead B, Opus 5.5 `$loop` | Web HEVC client, continuous preview, device UX, mobile polish | `817e5d2b8b4` (= base, no commits yet) |
| `goat2_opus_docs_design_devlog` | Lead C, Opus 5.5 `$loop` | This devlog, its README and the devlog rules | this commit |

## Verification Proofs

- Audit evidence EV-1 to EV-8 as described above, at `6f6e72a9ca6f` and on the Nightly build named there.
- Preview RCA: source reading at `817e5d2b8b4` with the `path:line` references above.
- NOT RUN: any device, simulator, emulator, unit or UI test for this entry; re-verification of every
  ledger line number at `817e5d2b8b4` (files were located, lines may have moved).

## Open Gaps

All of GAP-1 to GAP-14 and preview RCA items 1 to 5 are open at `817e5d2b8b4`. Next: lanes A and B
record their landed squash SHAs and proofs here per gap, including real-device checks of video,
control sync, keep-awake start and stop, and cleanup across pause, resume, disconnect and reconnect.
