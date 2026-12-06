# 2026-12-07 Web: resume a paused Android phone

Branch `goat2_android_resume_web`. Follow-up to `b5d2e24bf13` (persistent Android emergency-stop pause plus the
operator-only `POST /api/device/android/resume {serial, hostId?}`) and `b921c573b36` (device web/mobile UX).

## Problem

After Esc or emergency stop the host marks a physical Android phone `paused: true` in its device summary and keeps it
paused across discovery refreshes. The web Device panel had no control that called the resume route, so the phone stayed
paused until the host restarted.

## Change

- `apps/web/src/v1/seam/state/device.ts`: `deviceAndroidResume` posts `{serial, hostId}` through the existing device
  host client (bearer token from the live host config), refreshes device state after the call, and throws on an HTTP
  error or an `{ok: false}` body using the host's `message`. Exposed as `deviceEnvironment.androidResume`.
- `DeviceWorkspace` (open device): the physical Android bar now reads "Physical · USB · Paused" and shows **Resume**
  next to Disconnect. `DevicePanel` device list: the Physical badge adds "· Paused" and the row shows **Resume**.
  Both are disabled without the settings-write scope, like the iOS pause controls.
- A failure shows an error toast "Couldn't resume <device>" with the host's message. The button stays, and the label
  clears when the published device state drops `paused`.
- i18n: `deviceUi.resumeFailed` in all 9 web catalogs. v1-lift adapted SHA records updated for `DeviceWorkspace.tsx`
  and `DevicePanel.tsx`.

## Tests

Written first and seen failing (5 tests: no Resume on Android). `DevicePhysicalBehavior.test.tsx`: Resume appears only
on a paused physical Android phone, sends `{serial, hostId}`, and a failure shows the toast with the reason.
`DevicePanel.test.tsx` (real seam, fetch stubbed): the list row posts to `/api/device/android/resume` with the bearer
token and body; `{ok:false}` and a 404 error body both show the toast with the host's message.

