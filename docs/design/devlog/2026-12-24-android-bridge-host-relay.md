# Android companion bridge: host relay (AB-2)

## Goal

A phone that runs the GOAT Android companion app and is paired over Pen 2 shows up as a device on this
host. `device.open` and `screen.phone()` drive it next to USB, emulator and iOS devices, with no USB cable
and no adb. Every operation passes this host's own Phone Use guards, whatever the phone itself checks.

## Baseline & Audit Evidence

Base `530909ce44` (2026-12-24). Observed by reading code at that commit.

- `crates/goat2-phone/src/protocol_driver.rs` `PhoneDriver`: in-process drivers run behind `CommandEngine`
  (control epoch, taint, policy guard, privacy curtain, secret broker). A bridge driver fits here.
- `crates/goat2-phone/src/adapter.rs` `try_list_devices`, `list_devices`, `default_device_id`: any in-process
  driver hides every sidecar device. A bridge phone must not do that.
- `crates/goat2-phone/src/adapter/state.rs` `observe_with_image`: in-process drivers never return an image.
- `crates/goat2-host-screen/src/screen/phone_engine_handlers.rs` `tap_point_with_hold_opts`: a point tap is a
  touch begin and a touch end. The bridge only has complete taps and swipes.
- `crates/goat2-host-device/src/device/service_state.rs` `publish`: device rows are rebuilt from adb and hub
  listings, and a grant ends when its row leaves.
- `crates/goat2-host-ports/src/phone_policy.rs`: `HostPhoneAccessPolicy` already refuses a physical device
  without `allowControl`.
- `crates/goat2-host/src` is at 7,994 of 8,000 allowed lines, so the host wiring there must be a few lines.

## Wire contract `goat2-android-bridge/v1`

Agreed with the Android app lane on 2026-12-24.

- The phone opens the stream, the host accepts it, then the host sends requests and the phone answers and
  sends events. WebSocket path `/android-bridge/v1`, one JSON object per text frame. Over Pen 2 the path is
  on the existing `goat2` service, because Pen 2 admits paired phones on no other service. The same path on the
  host's local server takes a direct connection. Both need the upgrade proof. A raw stream carries one object per line.
- Request `{id, op, operationId?, params}`, response `{id, ok, result?, error?{code,message,retryable}}`,
  event `{event, tsMs, payload}`. Unknown keys are ignored.
- `observe` -> `{snapshotId, packageName, width, height, orientation, locked, secureScreen, nodes[]}`, node
  `{ref, role, text?, bounds{x,y,width,height}, enabled, editable, focused, passwordField}`.
- `screenshot` -> `{secureScreen, mimeType, width, height, dataBase64?}`.
- `tap {x,y,snapshotId?}`, `swipe {x1,y1,x2,y2,durationMs}`, `type {text,vaultSecret,snapshotId?,ref?}`,
  `press {key}`, `open_app {packageName}`, `notifications_list`, `notification_reply
  {key,identityHash,text,operationId}` -> `{status: sent|duplicate_suppressed}`,
  `control_state {action}` -> `{paused, revoked}`.
- Upgrade proof: headers `X-Goat-Bridge-Device`, `X-Goat-Bridge-Nonce` (32 bytes, base64url),
  `X-Goat-Bridge-Proof` = hex HMAC-SHA256(token, "device|" + deviceId + "|" + nonce). The 101 answer carries
  the proof over "host|" + deviceId + "|" + nonce.

## Plan

### 1. goat2-phone: companion drivers

- `adapter/companion.rs` (new): `CompanionDriverRegistrar {register, unregister}` implemented by the adapter.
  Companion ids never go to the sidecar. Listings return sidecar devices plus companions. The default device
  is a companion only when nothing else is there. Binding an explicit companion never starts the sidecar.
- `PhoneDriver::capture_screen_image` (default none). `observe_with_image` adds it for in-process drivers after
  every observation check has passed.
- `CommandEngine::unregister_device` ends the control lease (new epoch) and keeps a pause.

### 2. goat2-host-device: protocol, client, guarded session, driver

- `android_bridge_protocol.rs`: typed frames. Typed text has a redacted `Debug` and is wiped on drop. Fields
  that decide safety (`secureScreen`, `passwordField`) are required, so a reply without them is refused.
- `android_bridge_client.rs`: one reader and one writer task. 8 MiB per incoming frame, 4 MiB per decoded
  picture (`RELAY_FRAME_MAX_BYTES`), 32 calls in flight, a deadline on every call. The reader raises the fence
  on `paused` and `revoked` before anything else runs, and the writer checks it again right before each
  frame. A call that was written but not answered is reported as an unknown outcome, never as not sent.
- `android_bridge_session.rs`: the only way to reach the client. Before each input it takes a fresh
  observation and refuses when the app is protected, the screen is secure or locked, the app changed since
  the caller looked, the element moved, or the target is a password field. Text goes into a password field
  only with `vaultSecret`, and a vault secret goes only into a password field. The phone's error text is never
  shown or logged, only its checked code.
- Screenshots: fresh check, picture, second check, then decode and re-encode to a bare JPEG.
- Notifications: entries of protected apps are dropped. A reply needs a listed key with the same
  `identityHash`, otherwise `conversation_changed` without sending. An `operationId` with other content is refused.
- `android_bridge_replies.rs`: the phone suppresses a repeated `operationId` for 60 seconds only, so the host keeps
  its own record per phone across connections. A posted reply is never sent again. One without an answer may be
  sent again for 45 seconds and is refused after that. The record is in memory and ends with the host process.
- `android_bridge_driver.rs`: `PhoneDriver` over the session. A touch begin is checked and held on the host, and
  the matching end sends one tap or swipe.

### 3. goat2-host-device: pairing, registry, routes

- `android_bridge_pairing.rs`: a person issues a code (UI token only). 256-bit token, 10 minutes to first use,
  bound to the first deviceId, seen nonces refused, stored owner-only. Revoking deletes the token, so a
  revoked phone has to pair again.
- `service_android_bridge.rs`: the device id comes from the pairing (`bridge-<id>`), never from the phone. Row:
  physical Android, transport `android_bridge`, read-only until a person enables control. The choice is kept with
  the pairing so a redial does not lose it. Open skips adb and the hub. Resume needs the phone's own answer.
  Device support off and shutdown close every link.
- `android_bridge_http.rs`: the upgrade route, and pair and unpair routes for a person.

### 4. Wiring

- goat2-host-screen: `PhoneEngine::companion_registrar`. goat2-host-ports: hand it to `DeviceService`.
- goat2-host-ws: the upgrade route on the paired-phone router, for listed phones only. Removing the phone closes its
  stream.
- goat2-host: hands `DeviceService` to that router.
- goat2-host-core and the native apps are not touched.

### 5. Changes from the plan audit

An independent audit of this plan found eight P1 gaps. All eight are taken into the build.

1. Pen admits phones only on `goat2`: the path moved there (see the wire contract).
2. A host pause could land between the engine's check and the write. `PhoneDriver::fence_control` is called in the
   same critical section that changes the control epoch, and the writer compares the call's epoch right before
   each frame.
3. Notification replies skipped the engine. `PhoneEngineBridge::admit_control` asks the engine for the caller's own
   lease (owner, epoch, pause, stop, taint, wait-auth, curtain) and the reply is fenced by that epoch.
4. Secret fills lost their field. `PhoneDriver::fill_secret_at` carries the ref, and it is checked on the fresh
   observation. `fillLogin` is refused for companions.
5. Reconnecting cleared wait-auth and taint. A session is kept while its phone is away and only its link is replaced.
6. Emergency stop missed absent companions. One that registers during a global stop starts stopped, and resume-all
   covers phones that are away.
7. Control changes for a bridge id branch off before any adb identity logic, so USB grants are untouched.
8. A pairing used over Pen is bound to that phone's id, key and pairing time. A removed or re-paired phone needs a
   new code.

### 6. Found while checking the build

- Unpairing a phone or turning its control off could land between a connection reading the pairing and publishing
  the phone, which then went ahead with the old choice. Both now take the same lock as a connection.
- `erase_and_shutdown_reject_bulk_simctl_selectors_and_undiscovered_uuids` used the real device host with a fixed id it
  took for unknown. On a build Mac where a simulator has that id, the test erased it. It now uses the fake host.

### 7. Changes from the security review of the build

The first review of the full diff found three P1 and six P2 problems. Each P1 was reproduced by a test that failed
before its fix.

1. A connection that replaced an open one kept the old control lease. Registering a phone now ends the lease.
2. A `revoked` or `paused` sent right before the phone hung up could be lost. Both now survive the close and are
   applied however the connection ends.
3. An error code outside the protocol read as "not sent" and was shown. Only the codes of the protocol are passed on,
   and any other is `phone_refused` with an unknown outcome.
4. The reply record forgot old entries after 256 replies. It now holds 4,096 for at least a day and refuses new replies
   when it is full of younger ones.
5. Resume all now asks each paused companion phone, and keeps the pause of one that refuses.
6. A companion id is recognised by its form, so it never reaches adb or the sidecar, also before the phone connected.
7. Screens larger than 16,384 px are refused, and the password-field check of a swipe no longer walks along the path.
8. An observation that names no app returns no content. A `paused` or `revoked` event counts whatever else it says.

The second review found one P1 in the fixes and two P2. Each has a test that failed before its fix.

1. Resume all waited for the companion phones before it cleared the pauses, so a pause made during the wait was undone.
   It no longer waits. A paused companion phone stays paused until it answers, and is then resumed on its own.
2. While fixing that: an emergency stop did not stop a resume that was still waiting for a phone's answer, so a late
   answer undid the stop for that phone.
3. Resume all named companion phones to the sidecar. It no longer does.
4. A pause sent before the first `health` answer was lost. It is now recorded and applied when the phone connects.

The third review showed that an older resume could still undo a newer pause or stop of the same phone in two orders, so
the resume was redesigned instead of patched. A resume is bound to the connection and to the number of pauses at the
moment the person asked. Every pause a person makes and every emergency stop raises that number. When the phone has
answered, one step under the service state lock checks both, lifts the pause and clears its record. A pause or stop
lands either before that step and makes the resume fail, or after it and stays.

The fourth review found that a stop an agent makes with `phone.emergencyStop()` reached only the phone engine, so a
waiting resume could undo it. The engine now tells the driver about every stop in the step that makes it.

The fifth review, after the merge of `goat2`, found no P0 or P1. Its smaller findings are fixed as well: opening a
companion phone that is away no longer looks at adb, and a resume that began before the phone engine had the new
connection does not finish.

Checked against the Android app's published samples and its request handling: swipes are at most 3,000 ms, keys the app
does not have are refused here, and a `paused` answer to `open_app` is an unknown outcome, because the app checks once
more after it opened the other app.

Follow-up: no agent tool or route calls the notification list and reply yet. They are `DeviceService` methods, as this
lane was asked to deliver them.

## Threats and answers

| Threat | Answer |
|---|---|
| Phone claims another device's id | id comes from the host's pairing record |
| Another app on the phone dials in | HMAC proof with the pairing token, checked before the upgrade |
| Replayed upgrade | the last 4,096 nonces per pairing are stored and refused, also after a restart |
| Phone lies about its own checks | host checks policy on a fresh observation before each input |
| Password typed as normal text | refused on the host when the target or the focused field is a password field, or unknown |
| Secret or typed text in a log | redacted `Debug`, phone error text dropped |
| Pause lands while an input waits | fence checked again right before the write |
| Oversized or endless frames | size caps, bounded queues, deadlines |
| Reply goes to a changed conversation | identity hash checked on host and phone |

## Verification

Tests: golden vectors, client (caps, timeouts, cancel, disconnect, fence), pairing, session policy, and one loopback
run from the upgrade to a mid-session pause and revoke through `screen.phone()`. Then the crate tests, clippy,
fmt, ratchets, discipline, and an independent security review of the full diff.

NOT RUN: a real phone. The Android app is built in another lane and has no Pen transport of its own yet.
