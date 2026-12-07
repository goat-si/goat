# Physical iOS: native Rust backend default ON (agent-iphone v0.1.0-alpha.2)

## Goal
Physical iPhone mirroring and control run on the pure-Rust `NativeRustIosBackend` by default on Unix hosts,
with live video from the pinned `agent-iphone v0.1.0-alpha.2` daemon; the Python sidecar stays the
fallback (`GOAT2_LEGACY_PYTHON_IOS=1` or `GOAT2_NATIVE_RUST_IOS=0`, and Windows by default).

## Baseline & Audit Evidence
- Baseline: `goat2` at `fb6fe139a9c` (PR #4251 already landed).
- Observed (release asset): darwin-arm64 archive SHA-256 matches the pin; `agent-iphone --version` prints
  `agent-iphone 0.1.0` (no `-alpha.2` suffix), so `SIDECAR_VERSION` must be `0.1.0` or provisioning
  rejects every real binary with `VersionMismatch`. The cache manifest still keys on archive name + SHA.
- Observed (`serve --mock --token-file`): first stdout line is a JSON readiness record carrying
  `wsAddr` (loopback, ephemeral port) with the token redacted; the token is only written to
  `--token-file` (0600). No UDS method returns the WS address or token.
- Observed (WS): `/stream?deviceId=<id>` with `Authorization: Bearer <token>`; 401 without it; no
  `format` query (GHEV v1 only); errors arrive as a JSON text frame then close 1011.
- Observed (UDS): `lock_state` -> `{lockState: locked|unlocked|unknown}`; `keep_awake {action:start|stop|status,
  controlEpoch}` (start needs the active lease epoch); `wait_auth {action:begin|status|resume}` (begin
  returns challenge + host resume token, resume needs token + intent digest); `list_apps`, `pair_wifi
  {endpoint}`, `start_video`/`stop_video`/`video_status` (physical iOS only); `springboard_icons` is an
  honest `unimplemented`.
- Inferred (code): `goat2-phone` `SidecarTransport` spawns `serve` without `--token-file` and drops the
  readiness line, so live video cannot be reached through it; `Goat2PhoneAdapter::stop_streams` and
  `begin_wait_auth` only touch the in-process engine, never the daemon.
- Inferred (code): `foreground_from_detail` reported `locked: false` when the lock state was absent, so an
  unknown lock state allowed control (P2).
- Inferred (repo): nothing bundles `agent-iphone` and auto-install defaulted off, so default ON needs
  auto-install of the SHA-pinned public asset (opt out with `GOAT2_PHONE_AUTO_INSTALL=0`).

## Decisions
- `physical_ios/native_daemon.rs` supervises its own `agent-iphone serve --socket --token-file --ws-port 0`
  child (scrubbed env, spawn lock, 0700 per-process dir, bounded readiness read, stdout drained,
  bounded kill+reap) and the adapter attaches with `SidecarConfig::attach_socket`. `goat2-phone`
  `sidecar.rs`/`adapter.rs` stay untouched (sibling lane ownership).
- Stream endpoint = `ws://<wsAddr>/stream?deviceId=<id>` + Bearer; only `hvcc` (GHEV) is offered.
- Lock state fails closed: anything but an explicit unlocked (observation and daemon `lock_state`) is locked.
- Selection: Rust by default on Unix; `GOAT2_LEGACY_PYTHON_IOS=1` or `GOAT2_NATIVE_RUST_IOS=0` -> Python.

## Decisions (revised after Terra P/A REVISE and real-hardware capture)
- Live input: the daemon has no UDS `live_input`; taps and 60 Hz touches go to its `/input` WebSocket
  as `{deviceId, controlEpoch, event}`, one persistent connection per device, one reply per event
  (lost reply = `ActionEffect::Unknown`). `crates/goat2-host-device/src/physical_ios/native_input.rs`.
- Stream: `hvcc` and `annexb` both map to `/stream?deviceId=` (GHEV v1 frames are self-describing via
  the HVCC-length-prefixed flag; the web client's `extractHevcNalus` decodes either framing); MJPEG is
  refused. Frames are relayed byte-for-byte.
- Lock: unlocked only when the observation says `locked:false`, or when it is silent and the daemon's
  `lock_state` answers `unlocked` within 3 s; anything else is locked.
- wait_auth: daemon challenge (HID released), settle only when known unlocked AND (it was locked when
  the wait began OR the non-status-bar screen fingerprint changed by `diff_threshold`); the challenge is
  always resumed (an expired challenge stays pending on alpha.2 and would block control).
- Keep-awake: the backend takes a daemon lease (fencing only) when none is live, so read-only viewing
  keeps the phone awake; release stops it explicitly (a revoke does not, observed on the mock).
- No fake success: list_apps, springboard_icons, pair_wifi ask the daemon (springboard surfaces the
  daemon's honest `unimplemented`; pairing needs a Wi-Fi address and a verified UDID).
- Default: Rust on Unix hosts with a pinned release (macOS arm64, Linux x86_64/arm64); Python elsewhere
  or with `GOAT2_LEGACY_PYTHON_IOS=1` / `GOAT2_NATIVE_RUST_IOS=0`. Auto-install of the SHA-pinned asset is
  on unless `GOAT2_PHONE_AUTO_INSTALL=0`. `list_devices` never starts or downloads the daemon while
  usbmuxd shows no attached iPhone; daemon errors surface as `sidecar_unavailable`.

## Real-hardware evidence (reported by a capture task on another Mac, iPhone on iOS 27.3, alpha.2)
- `/stream` upgrades two viewers but delivers 0 frames in 15 s; `video_status` stays inactive.
- `lock_state` on the physical device does not answer (40 s, 75 s+).
- `serve` ignores SIGINT/SIGTERM (exits on SIGKILL); the supervisor kills and reaps.
- Upstream fixes are expected in `v0.1.0-alpha.3`; this branch is pinned to alpha.2 until then.

## Proofs (observed on this branch, macOS arm64)
- `cargo test -p goat2-phone` and `-p goat2-host-device`, default and `--no-default-features`: all pass
  (host-device 196 / 173, phone 14).
- Red/green by mutation: restoring the old unknown-lock read, the old refused stream endpoint, the old
  UDS live input path, or settle-on-unlock alone each turns its new test red.
- Opt-in smoke against the real alpha.2 binary (`AGENT_IPHONE_SMOKE_BIN`, no phone attached): supervisor
  start, endpoint, restart, list, stop; no leftover process.
- `cargo clippy -p goat2-phone -p goat2-host-device --tests -- -D warnings`, `cargo check -p goat2-host-core
  -p goat2-host --tests`, `pnpm check:ratchets`, `check-layers.py` (metadata and manifests): pass.
- NOT RUN: live video and live input on a physical iPhone through GOAT (alpha.2 delivers no frames on
  hardware; rerun after the alpha.3 pin), Linux and Windows hosts (CI).

## C review round 1 (Terra REVISE) and fixes
- Lock: unlocked needs the observation (`locked:false`, no lock banner) AND the daemon's `lock_state`
  (`unlocked`, within 3 s); either side saying locked is locked; all else unknown = locked
  (`combine_lock_state` in `native_backend_uds.rs`).
- Input: a request owns its socket while in flight (cancel = socket dropped, no stale reply reuse);
  an unknown outcome (write failed, reply lost, cancelled after write) taints the device; the next
  event triggers HID release + a fresh confirmed observation and is itself refused (`stale_screen`).
- Supervisor: stop and shutdown hold the state lock across kill + unlink; drop reaps on the runtime.
- wait_auth: only an explicitly Locked start counts as lock evidence; begin runs on its own task and
  a dropped wait still resumes the challenge (also when dropped between begin and its reply).
- `stop_video` errors other than "device gone" are reported; observe `screen_diff` and `wait_stable`
  are measured from AX layout + foreground app; an unreachable usbmuxd is `sidecar_unavailable`.
- Kept: default ON (the brief's goal). Release is gated by the coordinator on the alpha.3 pin plus a
  physical-iPhone proof of video and input before merge.
- Known parity gaps vs the Python sidecar (upstream agent-iphone lacks them): SpringBoard icon layout
  (honest error) and Wi-Fi pairing without an address over USB (needs the Wi-Fi address).
- Proofs: mutation red/green for each fix above (lock combine, taint, unknown start, dropped resume);
  host-device 199/199 three runs in a row; 50/50 runs of the daemon tests under load
  (`RUST_TEST_THREADS=4` + busy loops on a quarter of the cores) on a lane machine.

## C review round 2 (Terra REVISE) and fixes
- Screenshots (host `screenshot` endpoint and observe images) are captured straight from the daemon's
  observation and released only when the combined lock is unlocked (observation and daemon), no lock
  banner, no secure screen, curtain inactive and every element well formed; curtain fencing kept.
- The unknown-input taint gates every mutation (it lives in `ensure_adapter_control`, used by tap,
  tap-by-ref, swipe, text, key, button, launch and live touch); the channel re-checks it under its lock.
- wait_auth: the resume runs on its own task (a cancelled caller cannot interrupt it) with a reset
  fallback; `begin` runs on its own task without an inner timeout, and a begin answered after the
  wait gave up is resumed in the background; a begin that never answers is cleared by a reset (fresh
  begin + resume). Only the test that holds `begin` shortens the begin wait (per test thread).
- Proofs: mutation red/green (screenshot on the observation bit, taint on live touch only, resume tied
  to the caller, late begin unsettled); host-device 201/201 three runs in a row; wait_auth tests 20/20; daemon tests 50/50 under load again.

## C review round 3 (Terra REVISE) and fix
- Overlapping same-device waits could cross: one wait's background cleanup could reset another
  wait's live challenge. wait_auth is now serialized per device by a fence that its detached
  cleanup keeps until this wait's own challenge is known settled, so a reset only ever meets a
  challenge the same wait opened. When a begin's outcome is unknown (transport gave up), cleanup
  keeps the fence and watched status for 10 s (superseded in round 4: no wall-clock proof; the
  device is marked unknown until a new daemon generation).
- Test: overlapping A (begin applied, reply lost) and B (in progress) with distinct challenge
  ids/tokens; B stays pending and mutations are refused until B itself completes. Red without the
  fence.
- Note: the mutation helper restored files with their old mtime, so a few runs right after each
  mutation set tested a stale mutated binary (they failed; the red results stand). All green
  results above were taken after a rebuild; fresh rerun: host-device 202/202 three times, daemon
  tests 50/50 under load.

## C review round 4 (Terra REVISE) and fix
- A fixed watch window is not proof that a lost begin can no longer be applied. Now, whenever a
  wait_auth step's outcome cannot be proven (begin or reset reply lost, status unavailable, reset
  exhausted), the device is marked unknown for the current daemon generation: new waits and every
  mutation (`ensure_adapter_control`) are refused, and when the backend owns the daemon that
  generation is ended at once (the process is killed, so it can apply nothing more). The next start
  is a new generation and clears the mark. An attached daemon cannot be restarted from here, so the
  device stays refused (fail closed).
- Tests: a begin held on the daemon past the transport bound marks the device; B cannot begin and
  a tap is refused without reaching the daemon, also after the held begin lands; with an owned
  daemon the mark ends the generation and the next start clears it. Mutation red/green: mark not
  recorded, generation not ended, mutations not gated.

## C review round 5 (Terra REVISE) and fix
- Gap between a wait giving up on its begin (timeout or cancellation) and cleanup proving the
  outcome: mutations were admitted although the begin could still be applied. The per-device
  fence now also records the device as "wait_auth in flight" from before the begin is sent; it
  travels with the fence through every detached cleanup and is removed only when the fence drops
  (after the challenge is proven settled or the device is marked unknown). Every mutation path
  (`ensure_adapter_control`) refuses while it is set.
- Test: the daemon holds a begin before applying it; after cancelling the wait, and after the wait's
  begin timeout, a tap is refused without reaching the daemon; when the begin lands late, cleanup
  resumes it and taps work again. Red when only the unknown mark gates mutations.

## Pin bump to v0.1.0-alpha.3 (coordinator, 2026-12-08)
- All six assets pinned from the published `SHA256SUMS` (the darwin archive re-hashed locally and
  matches; the coordinator's message carried one extra digit in the linux-x86_64 hash, the published
  value is pinned). `--version` still prints `agent-iphone 0.1.0`.
- Upstream reports alpha.3 fixes the hardware findings above (frames on `/stream`, `lock_state` answers,
  SIGTERM exit, UDS `live_input`, DDI build probe, wait_auth/keep_awake cleanup). This branch keeps live
  input on WS `/input`.
- The opt-in smoke test now also reads the daemon lock state, counts real GHEV frames through the
  backend's stream endpoint and sends one harmless `touchCancel` through `send_live_touch` when a
  phone is attached (`AGENT_IPHONE_SMOKE_REQUIRE_PHONE=1` makes those mandatory).

## Pin bump to v0.1.0-alpha.4 (coordinator, 2026-12-08)
- All six assets pinned from the published `SHA256SUMS` of `v0.1.0-alpha.4` (darwin archive re-hashed
  locally and matches; `--version` prints `agent-iphone 0.1.0`). The coordinator reports alpha.4 was
  verified live on a physical iPhone (iOS 27.3) on another Mac; this lane ran no physical-device pass.
