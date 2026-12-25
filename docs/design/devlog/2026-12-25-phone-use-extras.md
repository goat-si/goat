# Phone Use extras: Android companion privacy, phone files, device tools and a benchmark

## Goal
A person can black out a companion phone while the computer works on it, stop it with a volume key, and hand files both ways. Agents get `phone.syslog`, `phone.record`, `phone.dnd`, `phone.voiceover`, `phone.files` and `openUrl` with a wait. A script measures Phone Use latency and step throughput and can be checked without a phone.

## Baseline & Audit Evidence
Base `goat2` at `e6651fe359` (includes #7326). Class C4: privacy overlay, files and logs that cross a trust boundary. Specification: `docs/prd/2026-12-25-roadmap/P2.md`, P2-08.

Read in code at that commit:
- E1. `PhoneMethod::ALL` has 27 methods. `PhoneOpenUrl` exists without a wait. `record`, `syslog`, `dnd`, `voiceover` and any file exchange do not exist.
- E2. The phone driver binary installed on the build machine names no log, do-not-disturb or screen-reader method. Not proven for the pinned version. The host already runs `adb` and `simctl` for device actions (`actions_android.rs`, `actions.rs`). VoiceOver on a simulator is an existing device toggle.
- E3. `AgentPresenceOverlay.suppressForScreenshot` sets the overlay to alpha 0 for a picture. A black cover hidden that way would show the screen at every screenshot.
- E4. `DeviceControlAccessibilityService.capture` refuses below API 30, but only after the overlay was hidden, and the host learns it from a failed call. `minSdk` is 29. Health does not name the capability.
- E5. The accessibility service does not ask for key events, so a volume key cannot pause.
- E6. The bridge has no file operation and no share target. A host request is limited to 256 KiB, an answer to 8 MiB.
- E7. The comment at `crates/goat2-host-device/src/physical_ios/native_backend_tests.rs:842` says the pinned driver cannot start live video. To be checked against the current stream code before it is rewritten.
- E8. Headroom: `goat2-host-src-lines` 7894 of 8000, `prompt-budget` 15124 of 15129, phone topic at most 7,500 B.

## Wiring
| Capability | Core (`goat2-phone`) | Device (`goat2-host-device`, companion app) | Host (`goat2-host-screen`, `goat2-host-ports`) | Agent surface |
|---|---|---|---|---|
| syslog, record, dnd, voiceover | `device_tools.rs`: request, reply, `PhoneDeviceTools` port | `device/phone_tools.rs`: adb and simctl | `phone_engine_tools.rs`, attached in `phone_policy.rs` | `prelude.js`, topic, `references/phone.md` |
| files | same port | `phone_tools_files.rs`, bridge `file_*` operations, `ShareInbox`, `ShareActivity` | same | same |
| openUrl wait | none | none | `phone_engine_surface.rs` | `openUrl` options |
| screen cover | none | `ScreenCover`, window capture, health `screenCovered` | refusal text | screenshot refusal |
| volume pause | none | `VolumePauseKey`, service flags | none, uses the pause of #7326 | none |
| screenshot capability | none | health `screenshotSupported`, driver returns no picture | none | observation without picture |
| benchmark | none | none | none | `scripts/bench-phone-use.ts` |

## Plan
### 1. Device tools port
`PhoneDeviceTools::run(device_id, request) -> Result<reply, error>`. The engine attaches it beside the companion registrar. Without a port, or on a device that cannot do it, the answer is `phone_tool_unsupported` and nothing is sent.

| Tool | Android over adb | iOS Simulator | Companion phone, physical iPhone |
|---|---|---|---|
| `syslog({ bundleId, lines?, sinceMs? })` | `logcat -d` of the app's processes | `simctl spawn log show` of the app's process | refused |
| `record({ durationMs })` | `screenrecord --time-limit`, then pull and delete | `simctl io recordVideo` | refused |
| `dnd({ enabled? })` | `cmd notification set_dnd`, read back from `zen_mode` | refused | refused |
| `voiceover({ enabled? })` | the installed screen reader in `enabled_accessibility_services`, other services kept | existing toggle | refused |
| `files(...)` | refused | refused | companion phone only |

Guards in the engine, before the port runs: binding, readiness, emergency stop, curtain, taint. A change (`dnd`, `voiceover` with `enabled`, a file push or removal) and `record` also need the control lease and yield to the person.
- syslog: `bundleId` is required and must be an exact, unprotected ID. 1..500 lines, bounded bytes, control characters removed. The reply is marked as untrusted text.
- record: 1..30 s within the cell's time. The foreground app is judged before, about once a second during, and after. A protected app, a lock, a secure screen, a curtain or a lost lease ends the recording and deletes the file. The file is written under the host's data folder with mode 0600, and old ones are removed by count and size.
- dnd and voiceover: a read never changes anything. A change is confirmed only by reading the state back, else the effect is unknown.

### 2. openUrl with a wait
`openUrl(url, { waitPackage?, timeoutMs? })`. After a confirmed open, the engine polls the foreground app until it is `waitPackage`. The answer adds `waited: { package, reached, elapsedMs }`. Not reached is no error, because the URL was opened. A protected `waitPackage` is refused before anything is sent.

### 3. Another machine's phone
`syslog`, `dnd` and `voiceover` cross machines, by the rule that remote use is allowed by default: reading needs `view`, changing needs `control`. `record` and `files` stay on the phone's machine, because their result is a file there. The reason stands next to the guard.

### 4. Screen cover (Android 13 and later)
The person turns it on in the companion app. An opaque black window lies under the control bar, which then offers "Show screen". It takes no touches, so the host's gestures reach the app below.
- Only the person lifts it: with the bar, with a pause of their own, or by opening the companion app. A pause by the host, a lost connection or a revoke leaves it up together with the bar.
- It is never hidden for a picture. On Android 14 and later the picture is put together from the app and keyboard windows. On Android 13 a screenshot is refused as `screen_covered`, not retryable. Observing the elements still works.

### 5. Volume key pause
Off by default. When on, the service asks for key events, and a press of volume down pauses as the person, at once. The press and its release are consumed. While paused, revoked or off, the key works as usual, so it never resumes anything.

### 6. Screenshot capability
`minSdk` stays 29. `DevicePort.canCapture` is asked before the overlay is touched. Health carries `screenshotSupported`. The host driver then answers "no picture", so an observation succeeds without one.

### 7. Phone files
- Phone to computer: a share target copies shared files into a private inbox of the app. Name reduced to a plain file name, at most 16 MiB a file, 50 files and 200 MiB, oldest kept, a full inbox refuses. Only `content:` addresses are read, and none that belongs to this app.
- Computer to phone: the host sends chunks, the app writes them to `Download/GOAT` through the media store once size and SHA-256 match.
- Host: `pull` writes to a new file in the host's data folder and checks the hash. `push` opens an absolute path without following links, requires a regular file and refuses the host's own data folder.
- Operations `file_list`, `file_read`, `file_remove`, `file_put` obey pause, revoke and lock like the others.

### 8. Benchmark
`scripts/bench-phone-use.ts` runs a fixed step list over a transport: `--dry-run` prints the plan, `--mock` uses a seeded fake phone and a fake clock, and a device run goes through a host. Report `goat2.phone-bench/1`: p50, p95, min, max for each step kind, steps per second, failures counted apart. `--compare` prints before and after.

### 9. Stale comment
Rewrite the comment of E7 to what the code shows.

## Acceptance
- Each refusal and guard above has a test that triggers it. The cover, the recording guard, file paths and the volume key have a test that fails without the guard.
- `PhoneMethod` counts, wire names, remote mapping, cursor class, budget class and sanitizer lists are complete, and the packaged prelude reaches each method.
- Floors: tests of the touched crates, companion app unit tests, Clippy, fmt, ratchets, parity, layers, discipline. No ratchet ceiling is raised.

## Out of scope
A Pen library in the companion app, record or logs on a physical iPhone, files over adb.

## Plan audit
Independent audit (Opus 5.6, high) of the plan above at `e6651fe359`: GO-WITH-FIXES, 0 P0, 8 P1, 13 P2, 3 P3. All 24 are accepted. These points replace what the plan says above.

- **A1, syslog content.** The text is redacted on the phone's own machine, with the static rules and the secret values this host knows, before it is cut to size.
- **A2, recording lifetime.** A task of the host owns the recording, the process on the phone and both files. It ends the recorder with an interrupt and deletes everything on cancel, emergency stop, pause, lost lease and time limit. Leftovers are removed at the next start.
- **A3, recording guard.** Every visible app counts, also in a split screen. Before an Android file is released, the app switches of the whole interval are read. If they cannot be read, the file is deleted. A simulator has no such history, and the reply says so.
- **A4, push.** A file is sent only from the roots the cell may upload from, through the staging that browser uploads use.
- **A5, cover.** Opening the companion app does not lift it. Only "Show screen" and a pause by the person do. While the cover is up, the bar stays, also over the companion app, without a connection and after a revoke.
- **A6, composed picture.** The canvas has the size of the display. A window whose picture differs in size from its bounds refuses the whole picture. Hidden areas are painted last.
- **A7, other machines.** `syslog`, `dnd` and `voiceover` need `control`, reading included, and count as input.
- **A8, inbox.** Inbox and staging belong to one pairing and are wiped on revoke and when another computer is paired.
- **A9, lists.** `is_effecting`, `sends_input`, the action redaction, the cursor exclusion and the sanitizer are filled in, with one test over `PhoneMethod::ALL`. `phone_open_url` is added to the sanitizer.
- **A10, text budget.** The core topic has 18 B left of 2,400. The method list there is shortened to make room. No limit is raised.
- **A11, settings.** Reading back the old value is the ordinary error `setting_not_applied`. Only an unreadable state is an unknown effect.
- **A12, missing picture.** An observation names why it has no picture. `screen_covered` and `screenshot_unsupported` join the code lists on both sides. A companion app that does not report `screenshotSupported` is asked as before.
- **A13, volume key.** The key passes only when a person already paused or access is revoked. A pause by the host becomes a pause by the person. A stroke whose press was consumed is consumed to its release.
- **A14, accessibility services.** Names are compared in full form, the list is read again right before the write, and the other services are checked afterwards. On a mismatch the earlier list is restored.
- **A15, cover window.** It ignores insets and is larger than the display in both orientations. The choice is saved and restored before control resumes. `screenCovered` comes from the attached window.
- **A16, capture rate.** The picture of the secure check is reused. The reply is marked partial when a dialog hides the window behind it.
- **A17, syslog identity.** Android selects by the app's user ID, the simulator by the executable of the app.
- **A18, share target.** The person has to accept a share in the app. A user prefix is removed before the address is compared.
- **A19, transfers.** 128 KiB of raw data a chunk. `file_put` and `file_remove` are control operations. Staging is deleted on pause, revoke, disconnect and timeout. The hash covers the bytes of the one file that was opened.
- **A20, record and the cell.** Phone calls of a cell run one after another, so `record` becomes `record({ action: "start", maxMs? })` and `record({ action: "stop" })`.
- **A21, benchmark.** The test runs against the fake sidecar socket of the Rust tests and in the scripts test step. The fake clock stays for the arithmetic only.
- **A22 to A24.** The port holds the device service weakly, is attached before the runtime check and follows the `native-rust-ios` feature. The text for an older machine names the new methods. A Rust test reads the bridge fixtures.

Not consulted: a separate architect. The lane asks for an independent plan audit, and that was done.
