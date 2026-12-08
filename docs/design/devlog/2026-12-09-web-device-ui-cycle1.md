# 2026-12-09 Web device UI Cycle 1 (Part 6C-3)

Branch `goat2_web_device_ui_p05_cycle1`, base `origin/goat2` @ `d61e5c523a`. Files: `apps/web/src/v1/seam/goat2/device/`,
the Device tab's subtree in `apps/web/src/v1/components/device/`, and new `deviceUi.*` keys in the 9 web catalogs
(the hard-coded-text ratchet requires them for `seam/goat2` UI).

## What changed

1. **Remote Device tab.** A thread on another machine no longer shows "isn't available yet". `RemoteDeviceView` reads
   that machine's device state over Pen 2 (`device_settings {kind: "state"}` with `machine`, the read Settings >
   Devices uses), gated on `host_status.remoteDevices`, every 5 s while shown. It lists the thread's devices there
   (paused / waiting for you / agent working) and other running devices. Status only: no device stream crosses Pen 2.
   An older home host gets a notice naming the machine.
2. **UI-01, one live view per device.** `DeviceLiveView` + `deviceLiveViews.ts`: the visible view shown last holds
   the device; another panel showing it (thread pane + bot pane in the workspace) says "showing in another panel" with
   Show here; closing the holder hands it back.
3. **M13, secure screen.** `deviceStreamSession` latches `secureScreen` on `device_locked` / `secure_screen_active`
   refusals (WS codes, and the HTTP fallback's "Device is locked" message), resets the canvas bitmap in the same call,
   drops frames, and ends the latch only on an accepted input sent after the latest refusal. `DeviceStreamView` hides
   media and 3D and shows a banner.
4. **PD-204.** Escape (key or `code` Escape, also when the IME reports `Process`) is checked before the IME guard on
   the hidden textarea and the screen; an open composition is dropped so its commit never reaches the device.

## Verification

- Red first: `c5050558f3` (remote tab, UI-01, M13 session, PD-204 failing); R2 regressions proven red against
  `b97b44cf0c` and with the freshness guard removed.
- `pnpm --filter @goat2/web` vitest `src/v1/components/device/ src/v1/seam/goat2/device/`: 19 files, 186 tests pass.
- `pnpm --filter @goat2/web typecheck`, `pnpm check:ratchets`, `pnpm check:i18n`, `check-discipline`: pass.
- C-Gate (gpt-6.1-terra xhigh): R1 FAIL (2 P1, latch/codes) -> fixed; R2 FAIL (2 P1, HTTP message, stale HTTP acts)
  -> fixed; R3 PASS at `c03e9129fd`.
- Live prototype (`?fake=artifacts`, Mac Studio thread) before/after via `screen.tab()`.

NOT RUN: real physical iOS / Android device, a live remote machine with `remoteDevices` (the fake host does not
advertise it, so the live shot shows the older-host notice), Android FLAG_SECURE (the client-runtime Android stream
path does not surface refusal codes; outside this slice), full workspace CI.
