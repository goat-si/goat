# Phone Use and Device panel resilience

## Goal
A dropped or refused device stream recovers or falls back to snapshots, a held-back screen says why, and every documented `screen.phone()` call works on physical iPhone and iPad, Simulators, Android emulators and ADB devices.

## Baseline & Audit Evidence
Baseline `goat2` at `3a9bd6149d`. Findings come from reading the source (inferred), except the reported iPadOS 18.6.2 USB failure that started this work.

## Wiring
| Surface | Core logic | Host and wire | Client | Proof |
|---|---|---|---|---|
| Physical iOS video | `physical_ios/protocol.rs`, `native_backend_media.rs` capability rule | `stream_proxy.rs` refusal frame and stream-end log | `hevcStreamClient.ts`, `deviceStreamSession.ts` | Rust gate and route tests, Vitest |
| Privacy curtain and lock | `native_backend_media.rs` capture status | Screenshot route codes 409 and 503 | `DeviceStreamView.tsx`, 9 locales | Vitest, Light and Dark captures |
| Simulator and Android video | `goat2-host-device` sessions and discovery | `hub_proxy.rs` restart and logs | `stream.ts` bounded retry and fallback | Rust tests, Vitest |
| `screen.phone()` | `goat2-phone` gestures | `goat2-host-screen` phone engine, `goat2-host-mcp-catalog` | `prelude.js`, phone skill docs | Cell tests, list comparison test |
| macOS camera | None | `build-dev-app.sh`, entitlements, signing roles | macOS permission prompt | Verifier tests |

## Decisions
- Daemon capability decides live video. The OS version is only logged.
- JUN approved the macOS camera permission for USB video on iOS 17 to 26.

- Plan review round 1 (independent, Opus 5.6 high): GO-WITH-FIXES, no P0, five P1, all accepted.
- Final review round 1 (independent, Opus 5.6 high) at `7094f06b40`: GO-WITH-FIXES, no P0, three P1, all in the Device panel and all fixed with a test that failed first:
  - A screenshot asked for before a curtain could remove it. A curtain now cancels the request.
  - On virtual devices an old picture stayed or came back when snapshots stopped or MJPEG ended. The canvas is now emptied.
  - A curtain covered a final error such as an unplugged phone. The error now replaces it.
  - One P2 fixed too: a fallback scroll reads the screen size wherever it is reported, so rows on an iPad are not missed.
- Final review round 2 at `59bd6545ad`: GO, no P0 or P1. Its one P3, a snapshot that blanked while an MJPEG attempt failed behind it, is fixed with a test.
- `goat2` gained its own check for a Simulator closed outside GOAT (`service_absence.rs`), which also ends the session. The one written here did less and was removed in the merge.
- Camera access goes to the main app only. A host that runs as a launchd service is not covered in this PR, because its need is inferred and untested.

## macOS camera boundary
macOS shows the screen of an iPhone or iPad on USB (iOS and iPadOS 17 to 26) as a camera, so capture needs camera access.

| Question | Answer | Basis |
|---|---|---|
| Who captures | A small tool that the phone daemon starts. The daemon is started by `goat2-host` | Read in source |
| Who macOS asks about, app-started host | The GOAT app. `Host.app` execs `goat2-host` in place and nothing on the way disclaims | Launcher source read, attribution inferred |
| Who macOS asks about, host run as a service | `goat2-host` itself, which has neither usage text nor entitlement. Not covered here: the panel shows snapshots | Inferred |
| What the app needs | `NSCameraUsageDescription`, and the camera entitlement where the hardened runtime is on (certificate signing) | Apple documentation |
| Who else may use the grant | Commands run by terminals and coding agents, as with the microphone. The usage text says so | Same attribution |

- The entitlement is in `entitlements.mac.plist`, for the main executable only. Electron's default helper used the same file and now has its own, without the camera.
- `verify-electron-fuses.ts` lists every Mach-O file in a built app and refuses the camera key on all but the main executable. The release verifier runs the same list on the signed DMG and ZIP.
- Without a permission handler, a page in GOAT's own window could open the camera. `appWindowPermissions.ts` refuses that and leaves voice input and tab recording alone.
- A site in the built-in browser still asks per site. Whether macOS then gives it the camera is untested.

## Verification Proofs
macOS camera part:
- `node --test scripts/verify-electron-fuses.test.ts scripts/release/verify-mac-signing.test.ts scripts/release/verify-mac-nested-entitlements.test.ts scripts/release/verify-release-artifacts.test.ts scripts/release/verify-mac-compile-cache.test.ts` -> 53 passed, 0 failed. One test signs a bundle with `codesign` and reads it back.
- Electron 45.7.0 with fake capture devices: without the handler a page got audio, video and tab capture. With it, video gave `NotAllowedError`, and audio and tab capture still worked.
- The new check on an installed, signed Nightly app: 31 files, no issue.

`screen.phone()` part:
- `cargo test` for `goat2-screen-cell`, `goat2-host-screen`, `goat2-host-mcp-catalog`, `goat2-host-skills`, `goat2-phone` and `goat2-host-device` -> 1999 passed, 1 failed, 2 ignored. The failure is `direct_cdp::ops_routes::tests::routes_mock_change_abort_and_hold_requests_of_a_real_page`, a real-browser test outside this change that passes on most runs.
- `cargo test -p goat2-host-ws -p goat2-host-ports` and the `remote_devices` and `remote_phone` tests of `goat2-host` -> passed. Clippy for the six crates and `cargo check -p goat2-host --all-targets` -> exit 0.
- On macOS these suites need a short `TMPDIR` without a link in it, such as a folder in `/private/tmp`: one upload test fails on the linked default and one socket path is too long for its resolved form.

- `python3 scripts/check-layers.py --manifests` and `scripts/check-frontend-layers.py` -> exit 0. The whole web unit suite -> 10148 passed, 3 skipped.

Web part:
- iPad Simulator (iPadOS, expo-device-hub 0.19.1): live frames stayed 2064x2752 in all four orientations, while snapshots came upright (2752x2064 in landscape), so a turned device would have shown them sideways. `snapshotOrientation.ts` now turns them into the live space. Pixel test in Chrome -> 3 passed.
- Device panel, stream client and ticket tests -> 332 passed, and 19 in Chrome. `pnpm typecheck`, `check:i18n` (9 languages, 0 missing) and `check:frontend` -> exit 0.

Rust host part, on the branch after merging `goat2` at `090a479ac6`:
- `cargo test -p goat2-host-device -p goat2-phone` -> 423 and 253 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-host-device -p goat2-phone --all-targets -- -D warnings` -> exit 0.
- `pnpm check:ratchets` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- 11 fixes were switched off one at a time, and the matching new test failed each time.

NOT RUN: physical iPhone, iPad, Android devices and emulators, the panel against a live Simulator (only the hub's frames and snapshots were compared), the camera prompt, Linux and Windows builds, and the load runs for tests with a fake child.

## Open Gaps
- The locked and protected states come from physical iPhones and iPads. No host path was found that reports them for a Simulator or emulator screenshot, so the panel's handling there is a precaution.
- When releasing control of an unplugged phone fails, the next listing tries again. If the phone returned and an agent claimed control in between, that claim can be ended and has to be made again.
- Several open panels retry at the same moments, because the waits have no random part.
- Snapshot orientation was measured on an iPad. An iPhone held upside down keeps its screen upright, and that case is not measured.
- A stopped hub, daemon or sidecar is logged when the next request notices it, not at the moment it exits.
- A hung adb can add up to 10 s to one Android listing.
- Whether macOS charges camera use to the app is inferred. It needs a live check with a signed build and an iPhone or iPad on iOS 17 to 26, including whether the first frames are black before the person answers.
