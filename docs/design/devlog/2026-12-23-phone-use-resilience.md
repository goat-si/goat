# Phone Use and Device panel resilience

## Goal
A dropped or refused device stream recovers or falls back to snapshots, a held-back screen says why, and every documented `screen.phone()` call works on physical iPhone and iPad, Simulators, Android emulators and ADB devices.

## Baseline & Audit Evidence
Baseline `goat2` at `3a9bd6149d`. Findings come from reading the source (inferred), except the reported iPadOS 18.6.2 USB failure that started this work.

## Wiring (planned)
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
- Camera access goes to the main app only. A host that runs as a launchd service is not covered in this PR, because its need is inferred and untested.

## Verification Proofs
Rust host part, on the branch after merging `goat2` at `090a479ac6`:
- `cargo test -p goat2-host-device -p goat2-phone` -> 423 and 253 passed, 0 failed, 1 ignored.
- `cargo clippy -p goat2-host-device -p goat2-phone --all-targets -- -D warnings` -> exit 0.
- `pnpm check:ratchets` -> exit 0. `node scripts/check-discipline.ts origin/goat2 HEAD` -> 0 findings.
- 11 fixes were switched off one at a time, and the matching new test failed each time.

NOT RUN: physical iPhone, iPad, Simulator, emulator and ADB devices, the camera prompt, Linux and Windows builds, and the load runs for tests with a fake child.

## Open Gaps
- A stopped hub, daemon or sidecar is logged when the next request notices it, not at the moment it exits.
- A hung adb can add up to 10 s to one Android listing.
- Whether macOS charges camera use to the app or to a service-run host is inferred and needs a live check.
