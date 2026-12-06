# Device Streaming & Real-Time Web Renderer Hardening (Stage 1 REA + Hydrogen H1–H6)

## Goal
Eliminate empirically verified protocol, latency, recovery, and GPU rendering defects across GOAT 2's physical iOS HEVC/GHEV pipeline, iOS Simulator / Android streaming proxy, and WebCodecs / WebGL2 / 3D renderer—grounded in the Stage 1 REA & Hydrogen H1–H6 wire specifications (`CON-H2-01..06`).

## Baseline & Audit Evidence
- **Baseline commit**: `c009a12e8ea` (`origin/goat2`, 2026-12-07).
- **Parallel read-only audits** (two subagents: Backend/Host REA cross-audit + Web Renderer audit) identified concrete defects (all inferred from source and reproduced with Red-First unit tests before fixing):
  1. **RTP 24,000 Hz clock & 32-bit wraparound (`CON-H2-01`)**: `crates/goat2-host-device/src/physical_ios/bridge_script.py` divided RTP timestamps by `90_000` instead of Apple `displayservice`'s `24_000 Hz` clock (3.75× timestamp compression) and failed to unwrap 32-bit RTP timestamp wraparound.
  2. **14B `DISPLAYSERVICE_NAL_TRAILER`, IRAP `16..=23`, `hvcC` accuracy & UDP reorder (`CON-H2-02..06`)**:
     - AP (`48`) packetization left the 14-byte trailer intact in both `crates/goat2-host-device/src/physical_ios/bridge_script.py` and `crates/goat2-host-device/src/physical_ios/hevc.rs`.
     - IRAP detection checked `16..=21` instead of RFC 7798 `16..=23` across `bridge_script.py`, `hevc.rs`, and `apps/web/src/v1/seam/goat2/device/hevcStreamClient.ts`.
     - `build_hvcc_config` hardcoded monochrome `chromaFormat=0` (`0xfc`) and 8-bit in both Rust and Python (plus hardcoded byte 21 `0x0f` and missing NAL-type checks in `hevc.rs`).
     - No bounded UDP sequence reorder buffer existed; PLI 1s cooldown left `needs_pli` stuck, tainting subsequent clean frames with `DISCONTINUITY`.
  3. **Parameter-set updates & instant reconnect IDR cache**:
     - `hvcc_sent` never reset on VPS/SPS/PPS changes (rotation / HDR transitions), and reconnects started cold with a black screen until a new IDR arrived.
     - `annexb_nals` duplicated VPS/SPS/PPS already present in an IRAP AU.
  4. **`9022` media sensor contention & foreign-client protection**:
     - On `start_video_stream` `9022` failure, `bridge_script.py`'s `finally` block invoked `stop_media_stream(stop_all=True)`, killing other clients' streams.
     - Routine viewer disconnects used `stop_all=True` instead of selective `stop_all=False` with `[RemoteSSRC]`.
     - `_is_9022_error` did not walk exception chains, missed `mediaStreamSensorInUse` / `notSessionOwner`, and could false-positive on port numbers (`59022`).
     - `send_input` (`touch_session`) swallowed `9022` as `502 upstream_error` instead of `409 sensor_conflict_9022`.
  5. **Host proxy, MJPEG & self-hosting isolation**:
     - `crates/goat2-host-device/src/physical_ios/stream_proxy.rs` lacked sidecar WS connect timeout, structured connect-error JSON frame, Ping/Pong keepalive timeout, and slow-viewer non-keyframe backpressure shedding.
     - `crates/goat2-host-device/src/device/mjpeg.rs` (`MjpegPartTracker`) permanently disabled still-frame tracking on RFC 2046 leading `\r\n` before `--boundary`; `WebRtcPeerRegistry` held hub/emulator leases across up to ~56 s of close retries after revocation.
     - `crates/goat2-host-device/src/device/hub_proxy.rs` could not drop leases on ticket revocation while downstream TCP write was stalled; `proxy.rs` lacked HTTP `.connect_timeout` and SSE `RecvError::Lagged` state resync; `local_host.rs` did not scrub host runtime env vars before spawning helper processes.
  6. **WebCodecs / WebGL2 / 3D Renderer (`apps/web/src/`)**:
     - `hevcStreamClient.ts` omitted `optimizeForLatency: true`, did not reset a congested decoder on fresh keyframes, dropped newer keyframes when SPS changed mid-probe, ignored `sink.present() === false`, and left `socket.close()` unguarded if `decoder.close()` threw.
     - `apps/web/src/v1/packages/client-runtime/src/device/stream.ts` triggered an Android 120-frame GOP replay flood and per-delta `reset-video` spam on backpressure (`decodeQueueSize > 8`), and discarded the initial SPS+IDR keyframe on connect/rotation.
     - `webglFrameRenderer.ts` stretched the first rotated frame into stale opposite-orientation backing dimensions and reallocated textures with `texImage2D` every frame instead of `texSubImage2D`; `phoneViewer.ts` rejected direct GPU `presentFrame` whenever the hidden flat canvas was downscaled.
     - `deviceStreamSession.ts` & `DeviceStreamView.tsx` allowed a finalized session to restart if unmounted during an in-flight `9022` `stop-all-streams` reset, flashed a fatal error overlay on transient WS reconnects instead of retaining the canvas frame, and skipped expired `wsTicket` refresh after `hadFrame === true`.

## Decisions
- **Preserve wire backwards compatibility**: Kept `buildPhysicalIosHevcUrl` (`?format=annexb`) and the WS `9022` JSON shape (`{ok:false, code, message}`) compatible with existing contracts while fixing all underlying protocol, clock, `hvcC`, caching, and recovery semantics.
- **Selective stop by default, `stop_all=True` only when explicit**: Routine viewer teardown calls `stop_media_stream(stop_all=False, identifiers=[RemoteSSRC])` (when supported by signature); `start_video_stream` failure skips `stop_media_stream` entirely so foreign clients are never killed.
- **Zero-copy 3D & safe orientation scaling**: `computeCanvasOutputSize` corrects strictly on portrait/landscape orientation mismatch (preserving explicit non-rotated aspect behavior), and `phoneViewer.presentFrame` reallocates its WebGL texture directly on size mismatch via `texImage2D` + `texSubImage2D` fast path.

## Active Branches/SHAs
| Branch | Owner | Scope | Baseline SHA (2026-12-07) |
|---|---|---|---|
| `goat2_neon_device_stream_renderer_rea` | Neon Device Stream & Renderer `$loop` | Backend HEVC/GHEV/9022/proxy + WebCodecs/WebGL2/3D renderer | `c009a12e8ea` |

## Verification Proofs
All checks executed on the current working tree (observed now, exit code 0):
- `scripts/disk-preflight.sh` → `ok` (preflight + `dev-machine-check` green).
- **Red-First verification (Round 1 + Round 2 P0/P1 review fixes)**:
  - Round 1: 5/5 Python REA tests, 2/2 Rust REA/MJPEG tests, and 6/6 Vitest renderer tests failed before fixes and passed after.
  - Round 2 (independent P0/P1 review fixes):
    - **P0-1 (`stream_proxy.rs`)**: Replaced cancel-unsafe `client_tx.send(next_msg)` inside `tokio::select!` with a dedicated cancel-safe writer task + `StreamOutboundQueue` (preserving `Text(sensor_conflict_9022)` ahead of `Close`, preserving `HAS_PARAM_SETS`-only frames on keyframe arrival, bounding non-GHEV binary frames). Red-First loopback WS test failed before fix and passes after.
    - **P1-2 (`phoneViewer.ts`)**: Removed `gl.texImage2D` call on Three.js immutable `CanvasTexture` (`texStorage2D`) on size mismatch; restored `return false` fallback to `canvasSink` + `updateLayout()`. Red-First real Chromium WebGL2 rotation test failed before fix and passes after with `gl.getError() === gl.NO_ERROR`.
    - **P1-3 (`bridge_script.py`)**: Bounded `_cached_keyframes` with 5 s TTL + 8-entry / 16 MiB LRU caps, evicted on normal viewer disconnect and locked state, avoided `emitted_irap_ts = 0` pollution, and enforced `discontinuity_pending = True` + non-IRAP delta blocking after cached IDR handoff replay. Red-First Python test failed before fix and passes after.
    - **P1-4 (`hevc.rs` + `bridge_script.py`)**: Hardened `RtpReorderBuffer` with `len >= 12` check, SSRC-change flush/reset (zero permanent drops on `>= 0x8000` seq jumps), and 35 ms oldest-packet reorder deadline (flushing single-packet loss within ~40 ms instead of waiting 129 packets). Red-First Rust & Python tests failed before fix and pass after.
    - **P2**: Reset Android `androidKeyframeRequested` on WS open/close (`stream.ts`, only latching when `socket.send` succeeds) and fixed `_is_9022_error` regex so `code:9022` / `ErrorCode:9022` match while `127.0.0.1:9022` / `:59022` remain rejected.
- `cargo fmt --check` → exit 0 (clean).
- `cargo test -p goat2-host-device` → `162 passed; 0 failed; 1 ignored` (including 30/30 embedded Python bridge unittest tests, 2.72s).
- `ls target/debug/deps/*.dSYM 2>/dev/null | wc -l` → `0`.
- `pnpm --filter @goat2/web exec vitest run src/v1/seam/goat2/device/ src/v1/components/device/ src/v1/packages/client-runtime/src/device/` → `25 passed (25)`, `175 passed (175)` (including 3 real Chromium 3D WebGL2 browser tests).
- `pnpm -r typecheck && pnpm check:ratchets` → verified green across all 43 workspace projects and 19/19 ratchets.
- `NOT RUN: live physical iOS 27.x DisplayService / 9022 hardware stream test (no physical device attached to this automated worktree run); full workspace cargo test --workspace (per compressed CI policy, scoped to touched crate goat2-host-device); full 745-file @goat2/web vitest suite after final edit (all 25 device/stream/renderer test files ran and passed).`

## Open Gaps
1. **P2 — Live hardware verification**: Validate 24 kHz timestamp smoothness, 10-bit HDR P3 `hvcC` decode, and live `9022` foreign-client coexistence against a physical iOS 27.x device over USB/LAN.
2. **P2 — Native Rust DisplayService / DEX migration**: Simulator and Android streams still proxy through `expo-device-hub` until the planned pure-Rust `phone-ios` / `phone-sim` / `phone-android` driver stack lands.
