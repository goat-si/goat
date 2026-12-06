# 2026-12-07 Device backend: keep-awake, stream format, instant policy sync

Branch `goat2_opus_device_backend_keepawake` (rebased onto `e22604bc5b8`). Scope: `crates/goat2-host-device/`,
`crates/goat2-host-core/src/mcp/device_dispatch.rs` (and its test file), this devlog. No web or mobile changes.

## What changed and why

### Physical iOS

- **Stream format (GAP-1).** The web client asks for `?format=annexb` on
  `GET /api/device/physical-ios/:udid/stream.hevc`, but the host proxy dropped the query, so the
  sidecar always sent hvcc. The proxy now validates `format` with `normalize_stream_format`
  (default `hvcc`, invalid -> 400 before any device work) and passes it through
  `PhysicalIosService::open_stream_viewer(id, format)` to
  `PhysicalIosBackend::stream_ws_endpoint_for_format`; the sidecar backend builds
  `ws://127.0.0.1:{port}/devices/{udid}/stream.hevc?format=...`. The trait default refuses
  anything but hvcc, so a backend can never silently serve hvcc to a client that asked for Annex-B.
  The bridge already framed both formats as 16-byte `GHEV` envelopes; a test now also pins the
  structured `sensor_conflict_9022` JSON error on the stream socket.
- **Instant policy sync (GAP-2).** After `POST pause`, `resume` and `control-mode` the proxy calls
  `DeviceService::sync_physical_ios_policy`, which writes the service's authoritative
  `paused`/`allowControl` into the device summaries and broadcasts the state, so
  `/api/device/state` and every SSE client update at once. It runs on errors too: pause and
  control-off flip the policy before the sidecar revocation can fail.
  After the rebase it sits next to Wave D's `update_physical_ios_policy`, which publishes on
  success and also clears the wait-auth banner on resume; the authoritative sync then finds no
  change, so success still publishes once, and a partial failure is still published.
- **Two-part keep-awake (GAP-3).** Modelled on the agent-iphone experiments backend
  (`renew_keep_awake`, `send_idle_reset_heartbeat`, daemon `_keep_awake_loop`):
  - RSD `PowerAssertionService` holding `AMDPowerAssertionTypeWirelessSync` and
    `PreventUserIdleSystemSleep` (300 s), renewed every 120 s on a fresh `AsyncExitStack` that
    replaces the old one only once it holds something, so a renewal never leaves a gap.
  - An IndigoHID Consumer-Control "Unassigned" press (`0x0C/0x00`, down, 15 ms, up) every 12 s
    on a keep-awake-owned HID session. It resets SpringBoard's backlight idle timer without
    opening DisplayService (Camera/Face ID stay usable) or registering a virtual keyboard (the
    software keyboard stays visible). Releasing input HID never ends it.
  - Lifecycle in Rust (`physical_ios/idle.rs`): `engage_keep_awake` runs when a stream viewer
    opens (read-only viewing included), when an input channel opens, and on actions; it is
    serialized with sleep/shutdown on the reclaimer's `operation` lock, so a concurrent pause or
    idle sleep always releases last. `sleep_inner` releases it (pause, idle timeout after the last
    viewer, shutdown). `keep_awake_active` now reflects the sidecar's answer, and a failed start
    backs off 30 s instead of re-probing on every action.
  - In the sidecar, `close_tunnel` (idle close, disconnect, `/internal/shutdown`) stops it, and a
    transport error inside the loop releases everything and invalidates the RSD.
- **Session-protected reclaim (wave-2 P1).** Minimizing the window or switching threads unmounts
  the stream view, so the viewer count drops to 0 and idle reclaim used to stop keep-awake after
  45 s and close the tunnel after 300 s while the thread's device session was still open.
  `reclaim_idle_if_due` now passes the UDIDs of open physical iOS sessions to
  `reclaim_idle_at_protecting`; those devices are not slept or closed unless paused. This mirrors
  Android's `has_active_or_pending_session_for` guard.
- **RSD and lock state (GAP-8).** A device call that fails with a transport error (connection
  reset, broken pipe, tunnel/device-gone exception names, checked through the cause chain)
  invalidates the cached RSD so the next call reconnects; other failures (decoder errors, 9022)
  keep it. On the stream socket only errors from the device frame source count; a failed write
  to one viewer's socket does not cut off other viewers or keep-awake. A keep-awake confirmation
  older than 15 s is re-checked on the next activity, so a sidecar that lost its RSD is noticed.
  The periodic reclaim pass does the same for viewed or session-held devices, so an idle open
  viewer notices too.
  Discovery no longer reports `locked` from `PasswordProtected` (which only says a
  passcode exists): it reads `DeviceInfoService.get_lockstate()` over an already-open tunnel and
  otherwise reports unknown. `PhysicalDeviceInfo.locked` is `Option<bool>`; the device summary's
  `locked` was already optional, so a missing value is the existing "unknown" wire shape.
- **Orientation and recovery hints (GAP-9, GAP-14).** `PhysicalActionRequest` takes an optional
  `orientation`; otherwise the last observation's orientation is used (portrait when none), and
  the sidecar input body carries the matching `rot0/rot90/rot180/rot270` token. Errors for
  `sensor_conflict_9022`, `device_locked`, `stale_screen`, `control_disabled` and
  `device_paused` carry a one-line next step (`hint` in proxy JSON, appended to MCP messages).

### Android

- **Keep-awake (GAP-4)** in `device/android_keep_awake.rs`: the first viewer of a serial reads
  `settings get global stay_on_while_plugged_in` (and `system screen_off_timeout` on Wi-Fi ADB,
  where the phone may be unplugged), applies `7` (AC | USB | wireless, scrcpy's choice), an
  unbounded screen-off timeout on Wi-Fi, and `KEYCODE_WAKEUP` (a no-op on an awake screen,
  unlike POWER). Holds are refcounted per serial. The serve-emu viewer tracker's deferred idle
  cleanup (after the 15 s grace and once no session holds the device) releases, `POST
  /api/device/adb/disconnect` restores before disconnecting, and `shutdown_all` restores every
  device. Restores put back the exact original value, or `settings delete` when it was unset. An
  original that is not an integer is never changed, and that check also keeps device-provided
  text out of the remote shell command line. Unit tests run with an adb shell that always fails,
  so they cannot touch an attached phone.
- **Restore records (review round 1).** The originals are a restore record that lives until every
  value is back on the device. A failed, timed-out or cancelled restore keeps it pending; the next
  viewer reuses it instead of reading GOAT's own `7` as the original; records persist in
  `<data dir>/device/android-keep-awake.json` (written before the first change, removed when
  nothing is pending) and the 6 s watcher retries pending restores, so a host restart or a phone
  that comes back finishes the job. Acquire and restore for one serial are serialized through
  completion by a per-serial lock, so a viewer arriving mid-restore can no longer save `7`.
- **Committed before changed (review round 2).** Store commits are serialized under one lock
  (snapshot, temp file, fsync, rename), so two phones cannot write the file out of order or
  share a half-written temp file. If the record cannot be committed (unwritable data dir, full
  disk), acquire refuses and the phone is not touched.
- **Diagnostics.** Unauthorized and offline adb entries now produce discovery notes ("accept the
  Allow USB debugging prompt", "reconnect") instead of disappearing.
- **Emergency stop resume.** Emergency stop marked physical Android paused only in the state
  snapshot: nothing enforced it, nothing could clear it, and the next refresh erased it. The
  pause now lives in `DeviceServiceInner.android_paused`, is overlaid on every published state,
  is enforced for agents (`device.open` refuses a paused device), and is cleared only by the
  operator-only `POST /api/device/android/resume` (UI bearer and origin check).

### Discovery and agent safety

- **Plug in and see it (wave-2 P2).** A presence watcher wakes every 6 s. It does nothing unless
  device support is on and at least one client is subscribed to device events. It compares the
  set of usbmuxd serials and `adb` server `serial:state` pairs, both read over their sockets
  (it never spawns `adb`, so it cannot start an adb server), and refreshes the device list only
  when the set changes. The first check after a client subscribes records a baseline. Drop and
  `shutdown_all` abort it.
- **`pick_device` (GAP-7).** Without a `deviceId`, simulators and emulators win over physical
  devices; a phone is chosen only when no virtual device exists, or by explicit id or open session.

## Decisions

- Keep-awake is owned per device by the idle reclaimer, not by each viewer, so a second viewer or
  an action never sends a second start and the release path is the single `sleep_inner`.
- Keep-awake stops on pause (the brief) rather than continuing through pause as the experiments
  daemon did, so a paused phone may auto-lock.
- The idle cleanup releases Android keep-awake only when no session holds the device, so a
  minimized Android viewer with an open thread session also stays awake.
- `locked: None` over `false` when unknown: discovery must not claim a phone is unlocked.

## Verification

- `scripts/disk-preflight.sh`: ok, 824 GB free.
- `cargo test -p goat2-host-device`: 152 passed, 0 failed, 1 ignored (pre-existing, needs a real simulator).
- `python3 -m unittest test_bridge_script_stream` (in `crates/goat2-host-device/src/physical_ios`): 15 tests OK.
- `cargo test -p goat2-host-core --lib mcp::device_dispatch`: 7 passed, 0 failed (includes the
  virtual-first pick and paused-open refusal tests).
- Red first: with each fix neutralized (proxy sync call, format pass-through, session protection,
  viewer keep-awake engage, Android pause overlay, tracker keep-awake acquire) the new tests
  failed (7 failed, 137 passed); restoring the files byte-for-byte (`cmp`) made them pass. The
  new Python tests run against the base `bridge_script.py`: 6 of 7 fail; the 9022 test pins
  behaviour that already existed.
- Review round 1 fixes, red first: the restore/acquire race test failed on the first commit (the
  new acquire read `7`) and passes now; the viewer-write test fails against the first commit's
  bridge script and passes now. The failed-restore, restart and cancellation tests use the new
  record API, so they cannot run against the old code.
- Review round 2 fixes, red first: the unwritable-store test failed on the second commit (the
  phone was changed anyway) and the concurrent-commit test failed there (overlapping commits);
  both pass now. The reclaim revalidation test (P2) was added with its fix.
- NOT RUN as red: the two host-core `device_dispatch` tests against the base (another 6-minute
  host-core build on a loaded machine). On the base, `pick_device` returns the booted physical
  iPhone listed first and `device.open` opens a paused device, which is what those tests reject.

## Review

Independent review (codex `gpt-6.1-terra`, high), round 1 on the first commit: FAIL with two P1s,
both fixed red first in the second commit:

- P1: a failed or interrupted Android restore dropped the original values.
- P1: a restore could race a new acquire, which then saved GOAT's `7` as the original.
- P2 (fixed): a viewer-side socket write error could invalidate the shared iOS RSD.
- P2 (fixed): the Rust keep-awake flag stayed true after the sidecar lost its RSD.
- P2 (handoff, outside this lane): the web Device panel has no Android resume control yet; the
  backend route `POST /api/device/android/resume` is ready for it.

Round 2 (same reviewer) on the second commit: FAIL with two new P1s in the record persistence,
both fixed red first in the third commit. Per the two-round cap there is no round 3; the fixes
are proven by the tests above.

- P1: concurrent serials could commit the store file out of order or collide on its temp file.
- P1: a failed store write did not stop the phone from being changed.
- P2 (fixed): an idle open viewer never revalidated keep-awake.

## Limits

- NOT RUN: real hardware. Power assertions and the IndigoHID pulse follow the reference
  implementation, which was verified on iOS 27, but this branch was only exercised with fakes;
  whether a second IndigoHID session alongside the input one is accepted on every iOS build is
  unverified. Android settings changes were exercised with a fake adb shell only.
- If the host is killed while an Android phone is held, the phone keeps `stay_on_while_plugged_in
  7` until the next host starts and its watcher restores the persisted record (or the next viewer
  session does).
- iOS power assertions end with the sidecar's RSD connection, so a killed sidecar releases them.

