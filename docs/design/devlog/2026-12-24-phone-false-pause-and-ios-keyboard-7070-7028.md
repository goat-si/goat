# Phone Use: false pause without a person (#7070) and touches refused with the iOS keyboard open (#7028)

## Goal
A phone is paused only when a person or an emergency stop paused it, and a resume really ends that pause. An emulator or simulator never waits for a person because of a pause nobody made. With a normal software keyboard open, coordinate taps and swipes work. Password fields stay protected.

## Baseline & Audit Evidence
`goat2` at `5e107bed94`, pinned sidecar `v0.1.0-alpha.29`.

### #7070, measured with the pinned Linux sidecar (`serve --mock`)
1. `estop {}` stores a global stop in `pause.json` next to the socket.
2. `control {action: "resume_all"}` answers `invalid_argument`. The host read that as "not supported" and went on.
3. `control {action: "resume", deviceId}` answers `control_locked: global emergency stop is active in pause.json`. Only `resume {}` ends it, and that also forgets every taint.
4. A daemon started later in the same folder answers `control status` with `paused: false` and grants `claim`, but refuses every input with `control_paused`.
5. The sidecar gives the same sentence for every pause ("paused after human takeover or emergency stop") and no reason.

### #7070, read in source
- Turning device support off sends the global stop and stops the shared daemon, whose folder stays. Turning it on called `resume_all` while no daemon ran, so the host forgot the stop and the daemon kept it. A person's resume then failed on point 3.
- The host called every pause without a reason `sidecar_transition`. Only closing an open session, or a shutdown or erase through GOAT, cleared it. `device.open` refused the device first. With no open session nothing could end the pause, also not a restart of the emulator. The record is keyed by device id, so iOS Simulators behave the same.
- `device.open` said "paused by the person" for every pause.

Reported by the owner (2026-12-24): `goat-dev` froze on an overloaded Mac (`adb_fail`, `input_release_failed`), was restarted, and stayed paused for 25 minutes and a clean boot. What made the sidecar pause it there was not reproduced.

### #7028
- For a tap or swipe only `verify_sidecar_mutation_foreground_inner` returns `screen_not_readable`, when `parse_secure_boxes` calls the element list incomplete.
- The keyboard is not the cause. iOS 27.3 Simulator, Settings with the keyboard open: 48 elements, each with a role and a boolean `isSecure`, no truncation flag. Tap and swipe were sent.
- One long text is. Same Simulator, Reminders, keyboard open, raw background observations of the same screens:

| Longest text on screen | `v0.1.0-alpha.23` and `.24` | `v0.1.0-alpha.26` and `.29` |
|---|---|---|
| short | `truncated` absent, 3 of 3 each | absent, 3 of 3 each |
| 251 characters | absent, 3 of 3 each | absent, 3 of 3 each |
| 271 characters | `truncated: true`, 3 of 3 each | absent, 3 of 3 each |
| 3000 characters | `truncated: true`, 5 of 5 each | absent, 5 of 5 each |

- In all 56 frames the surface was attested and every security flag was clear. No element was missing.
- Until #7020 (merged 2026-12-22 04:14 UTC, four hours before the report) the host refused every touch on a `truncated` list. The new test feeds the recorded frame to the host: with that older rule it answers `screen_not_readable`, with the current one the touch is sent.
- So the reported refusal was already fixed on `goat2` by #7020 and by the sidecar pins from `v0.1.0-alpha.25` on. Inferred, not observed: that the reporter's host was older than #7020.
- A second refusal was still there. Safari with a page that keeps growing: 2 of 32 gestures were refused with `surface_metadata_invalid`, and the next one worked without a new `observe()`. A frame of that kind was recorded while an app started (`truncated: true`, `surfaceAttested: false`, banner `ax_tree_truncated`).

## Decisions
### Pauses
- A person's resume ends a stored global stop, pauses again every other connected device that nobody resumed, and keeps their taints. If that fails, everything is stopped again.
- A person's resume that the daemon could not hear is remembered and delivered before control is next handed out. A newer pause or stop cancels it.
- The engine adapter and the iPhone panel's adapter share the pause records, the remembered resumes and the count of stops, in `PrivacyCurtainGate`. A stop or pause that lands during a resume stays.
- Turning device support off is its own stop. Turning it on ends only that one.
- The device-list watcher and `clear_ephemeral_pause` never end a global stop.

### Emulators and simulators (owner, 2026-12-24)
- A pause without a known person ends by itself on `device.open`, when the device runs again, and when its session closes. The device has to run and be readable. Otherwise the pause waits for the next open.
- It stays after a person's pause or takeover, an emergency stop, while a person uses the device, while a curtain is up or a step is handed to a person, and while a secure screen shows. The sidecar has to list the device as virtual and to read its screen.
- A physical phone never recovers by itself. There the same pause is called `unknown` and stays until a person resumes it.
- `device.open` and `phone.*` name the real reason.

### Touches
- The check before a touch reads once more after a frame whose only fault is that it was not attested. The touch is sent only when the second frame is attested, and that frame is screened for secure elements as before. Home keeps deciding on the first frame.
- An element without a role still makes the list unreadable. An audit rejected a rule for keyboard keys: labels, roles and positions come from the app and cannot prove that an element belongs to the keyboard.

## Known limits
- `agent-iphone stop` run by hand in GOAT's private folder while the daemon is down: a remembered resume ends that stop. On an emulator or simulator a single-device stop of that kind also ends with the next `device.open`.
- The watcher can handle an old resume after a newer pause of the same device. The next device list pauses it again.
- A pause of one device made while device support is off is not kept.
- After a global stop was ended, only GOAT remembers the pause of a device that is not connected.

- After a sidecar restart, a pause that only `pause.json` holds is seen at the second refused input. Closing the session does not end it before that. `device.open` does afterwards.
- One recovery runs at a time, so an emulator that answers slowly delays the recovery of another.
- A single-phone stop that lands between the last check and the resume of an iPhone, during a resume of everything, can still be ended in the sidecar.

## Verification Proofs
- Reviews (independent): plan audit with blocking findings, all addressed. Code reviews found 2, 1 and 3 P1. The last one, of commit `8dadf93cf7`, found 0 P0 and 0 P1. Three of its P3 were fixed after it.
- Library tests: `goat2-phone`, `goat2-host-device`, `goat2-host-ports`, `goat2-host-mcp-dispatch` and the phone tests of `goat2-host-screen` pass. Line counts, ratchets and test numbers are in the pull request.
- Red first: the first #7070 tests failed in 6 cases on the baseline, and the test for the second read failed before its fix. For the later rules, removing the check makes a test fail: person's pause, secure screen, physical phone, simultaneous recoveries, late emergency stop, Home. The recorded long-text frame gives `screen_not_readable` with the rule from before #7020.
- Clippy with `-D warnings` on the changed crates, rustfmt, surface and client parity, and the discipline check pass. `goat2-host-core` stays under 88,000 production lines.
- Known failure outside this change: `direct_cdp::ops_wait::function::tests::a_function_wait_is_read_only_bounded_and_masked` in `goat2-host-screen` also fails on the baseline on the Linux machine used here.
- NOT RUN: a real phone, emulator or Simulator with this change
- NOT RUN: the frozen emulator from the report, and a live GOAT Native thread on iOS 27.0
- NOT RUN: the React Compiler ratchets (no web packages installed, no web file changed)
- NOT RUN: whole-workspace tests, macOS and Windows
