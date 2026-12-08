# Phone single shared daemon, device stream freeze recovery & dogfood fixes

## Goal
Fix live GOAT 2 phone/device integration bugs found on `goat2-v0.1.0-nightly.20261207.5` (plus simulator and Android emulator dogfood findings `SIM-12`, `SIM-03`, `SIM-08`, `SIM-10`, `AND-09`, and Android keyframe retry) without touching any physical USB device:
1. Share a single `agent-iphone serve` daemon per `goat2-host` across both `PhysicalIosService` (`device.*` / sidebar) and `Goat2PhoneEngine` (`screen.phone()`), and serialize per-device `screenshot_png` calls.
2. Eliminate desktop and mobile device video stream freezes across HEVC proxy, WebCodecs HEVC client, AVCC/SEMU `stream.ts`, and Mobile physical iOS preview.
3. Wire `screen.phone().observe({ screenshot: true, includeMedia: true })` to return a fail-closed image block (`AppImage`) while stripping raw `screenshotBase64`.
4. Default omitted `ObserveOptions` fields and align `device.open` `quickStart` `/act` and `orientation` docs with actual daemon schemas.
5. Clear `tainted_session` on clean unlocked `phone.observe()` (`SIM-03`), unwrap `agent-device` NDJSON `type: "response"` envelopes for `/artifacts/<id>` grants (`SIM-08`), and flush `agent-device` session release before killing an emulator on `device.close(shutdown: true)` (`AND-09`).

## Baseline & Audit Evidence
Baseline `origin/goat2` `124cbe6f249` (2026-12-08).

- Inferred from code: `crates/goat2-host-device/src/physical_ios/native_daemon.rs` and `crates/goat2-phone/src/sidecar.rs` @ `124cbe6f249` spawned two separate `agent-iphone serve` daemons on different Unix sockets (`native_daemon.sock` vs `sidecar.sock`). Reported from iOS 27.3 `dtremotedisplayd` REA: duplicate `startmediastream` sessions shut down the first stream, and `dtscreencaptured` rejects concurrent screenshot calls while emitting ~4 MiB 16-bit PNGs on XDR displays.
- Inferred from code:
  - `crates/goat2-host-device/src/physical_ios/stream_proxy.rs` @ `124cbe6f249` dropped the upstream WebSocket sink (`_tx`), never answered upstream `Ping`, capped queued frames at 8, and never recovered from an `awaiting_keyframe` stall or GHEV `DISCONTINUITY` delta.
  - `apps/web/src/v1/seam/goat2/device/hevcStreamClient.ts` @ `124cbe6f249` defaulted `maxDecodeQueueSize` to 2, fell back permanently on any single `VideoDecoder` error, and had no keyframe-wait or decoder-stall recovery timer.
  - `apps/web/src/v1/packages/client-runtime/src/device/stream.ts` and `packages/v1/client-runtime/src/device/stream.ts` @ `124cbe6f249` reset `ownReadTimer` on raw `reader.read()` bytes without bounding `awaitingKeyframe` delta drops or silent `VideoDecoder` stalls (`SIM-12`), and left `androidKeyframeRequested` latched forever if `reset-video` was missed.
  - `apps/mobile/src/features/devices/PhysicalIosDevicePreview.tsx` @ `124cbe6f249` built Base64 strings via O(N^2) byte-by-byte concatenation (stalling Hermes on ~4 MiB PNGs), lacked 401/403 `onUnauthorized` ticket refresh, and hid transient poll stalls behind an existing retained frame.
  - `crates/goat2-host-screen/src/screen/phone_engine.rs` @ `124cbe6f249` ignored `screenshot` / `includeMedia` on `phone.observe()` and never called `clear_taint()` after a clean observation (`SIM-03`). `crates/goat2-phone/src/adapter.rs` called `self.engine.clear_taint()` / `is_tainted()` unconditionally even for sidecar-only devices.
  - `crates/goat2-host-device/src/device/agent_proxy_scope.rs` @ `124cbe6f249` inspected only top-level `response["result"]["data"]["artifacts"]`, missing `agent-device` NDJSON `{"type":"response","response":{...}}` envelopes and causing 403 on `/artifacts/<id>` downloads (`SIM-08`).
  - `crates/goat2-host-device/src/device/mod.rs` @ `124cbe6f249` called `shutdown_device()` before `agent_releaser.flush()` on `device.close(shutdown: true)`, racing Android IME restore against a killed emulator (`AND-09`).
  - `crates/goat2-host-device/src/physical_ios/phone_use.rs` @ `124cbe6f249` required every `ObserveOptions` field on `POST /observe` (`#[serde(default)]` missing), and `quick_start` / `phone.md` omitted the `/act` `{"command": ...}` wrapper and listed `orientation <portrait|landscape>` instead of the valid 4-value set (`SIM-10`).

## Decisions
- Shared daemon boundary: introduced `goat2_phone::SidecarDaemonProvider` implemented by `NativeDaemon`, constructed once in `crates/goat2-host/src/server.rs`, injected into both `HostOptions.shared_phone_daemon` (`DeviceService`) and `Goat2PhoneEngine::for_daemon_provider`. Kept `NativeRustIosBackend::with_shared_daemon` in `native_daemon.rs` to keep `native_backend.rs` under 1,000 lines.
- Fail-closed observe image handling: extracted `crates/goat2-host-screen/src/screen/phone_observe_image.rs` to validate privacy curtain stability, lock/secure flags, full pre-truncation elements, PNG/JPEG signatures, and `ctx.limits.image_bytes` before attaching `AppImage`.
- Stream watchdogs: armed `armDecoderStallWatchdog` / `armDecoderStallTimer` BEFORE `decoder.decode()` so synchronous `output()` callbacks clear the watchdog immediately; armed iOS `keyframeWaitTimer` only on dropped deltas while `awaitingKeyframe` so genuine silence stays governed by the 15s read timer.
- `device.close(shutdown: true)` ordering: extracted `prepare_shutdown_device` so disallowed shutdowns (physical devices, unowned emulators) still fail closed before mutating sessions, while permitted shutdowns drop sessions and flush `agent_releaser` before invoking `shutdown_device`.

## Active Branches/SHAs
| Branch | Owner (lane/thread) | Scope | Tip or landed SHA (date) |
|---|---|---|---|
| `goat2_neon_single_phone_daemon_and_stream_freeze` | phone single-daemon & stream freeze lane | `goat2-phone`, `goat2-host-device`, `goat2-host-screen`, `goat2-host-core`, `goat2-host`, `goat2-host-skills`, `apps/web`, `apps/mobile`, `packages/v1/client-runtime` | see PR (2026-12-08) |

## Verification Proofs
- Observed (after final edits; re-run recorded before PR open):
  - `RUST_TEST_THREADS=4 cargo test -p goat2-phone -p goat2-host-device -p goat2-host-screen -p goat2-host-skills`
  - `RUST_TEST_THREADS=4 cargo test -p goat2-host-core -- phone_policy`
  - `cargo clippy -p goat2-phone -p goat2-host-device -p goat2-host-screen -p goat2-host-skills -p goat2-host-core -p goat2-host --all-targets -- -D warnings`
  - `cargo fmt --check`
  - `pnpm --dir apps/web exec vitest run src/v1/packages/client-runtime/src/device/stream.test.ts src/v1/seam/goat2/device/hevcStreamClient.test.ts src/v1/components/device/deviceStreamSession.test.ts`
  - `pnpm --dir apps/web exec vitest run --project browser src/v1/seam/goat2/device/DeviceStreamView.browser.test.tsx`
  - `pnpm --filter @goat/mobile exec vitest run src/features/devices/PhysicalIosDevicePreview.test.tsx`
  - `pnpm --filter @goat/client-runtime exec vitest run src/device/stream.test.ts src/device/streamFrames.test.ts`
  - `pnpm -r typecheck`
  - `pnpm check:ratchets`
  - `python3 scripts/v1-lift.py --check`
  - `node scripts/check-discipline.ts origin/goat2`
  - `ls -d target/debug/deps/*.dSYM 2>/dev/null | wc -l` -> `0`
- `NOT RUN: live physical iPhone USB/Wi-Fi smoke test (prohibited in this lane; physical USB hardware is reserved for another lane).`
- `NOT RUN: iOS/Android native simulator/emulator runtime smoke tests (covered via deterministic fake-host, fake-daemon, unit, and Chromium WebCodecs tests).`
