# Physical iOS `sidecar.rs` and `native_backend.rs` Decomposition

## Goal

Decompose and deduplicate two `>1,000L` production Rust files in `crates/goat2-host-device/src/physical_ios/`—`sidecar.rs` (1,622L) and `native_backend.rs` (1,442L), file-disjoint from PR #7846's `mod.rs`/`stream_proxy.rs` work—so every modified and newly created production `.rs` file is `<= 1,000L` (target 200–650L), behavior and public/internal API paths remain identical, and `crates/goat2-host/tests/vault_fence_starts.rs` stays green without modifying any allowlist or ratchet ceiling file.

## Baseline & Audit Evidence

- **Baseline commit (`origin/goat2`)**: `2123945b075ace082fb868b45d768a415a0eab23` (2026-12-29).
- **Observed now (baseline)**:
  - `crates/goat2-host-device/src/physical_ios/sidecar.rs`: 1,622 lines.
  - `crates/goat2-host-device/src/physical_ios/native_backend.rs`: 1,442 lines.
  - `pnpm check:ratchets` baseline: `rust-file-lines-over-1000` at `100 / 118`.
  - `python3 scripts/check-layers.py --manifests`: 80 crates, 0 without a layer, 0 layer violations.
- **Inferred from reading code (`2123945b`)**:
  - `crates/goat2-host/tests/vault_fence_starts.rs:155` pins `("goat2-host-device/src/physical_ios/sidecar.rs", 1, Asks)` and scans non-test `.rs` files for `Command::new(` / `posix_spawn`. Keeping `sidecar_command` directly in `sidecar.rs` with `vault_fence::program::unchangeable` and `fenced_start::log_refusal` preserves the exact single spawn site.
  - Repeated boilerplate inside `sidecar.rs` (`2123945b`): live running sidecar gate/liveness lookup duplicated across `forget_tailnet_host`, `revoke_control`, and `set_keep_awake`; repeated mutex poison-recovery locks for `live_touches` and `protected_apps`; repeated agent/operator sensitive-app policy assembly in `send_input_for` and `launch_app_for`.
  - Repeated boilerplate inside `native_backend.rs` (`2123945b`): repeated Developer Mode probe/fallback branches in `check_open_readiness`; duplicated receipt Developer Mode error recording in `foreground_state` and `observe`; duplicated post-capture privacy curtain verification in `screenshot_png`; duplicated live-input WebSocket/adapter dispatch across `send_live` and `Tap` (`TouchBegin`/`TouchEnd`); duplicated operator/agent HID command routing across `KeyPress`, `Button`, and `dispatch_swipe`.

## Decisions

- **Keep `sidecar_command` in `sidecar.rs`** (lane, 2026-12-29): Preserves `vault_fence_starts.rs` allowlist invariant with 0 changes to `vault_fence_starts.rs`. Child submodules call `super::sidecar_command(...)` with zero `Command::new(` or `posix_spawn` call sites in any submodule.
- **Split `sidecar.rs` (1,622L -> 332L) into 5 child submodules** under `crates/goat2-host-device/src/physical_ios/sidecar/` (re-exporting all existing public/crate items from `sidecar.rs` without touching `physical_ios/mod.rs`):
  - `sidecar/normalize.rs` (140L): HID key/modifier/button/edge-gesture and stream-format normalization (`normalize_sidecar_input_command`).
  - `sidecar/install.rs` (244L): venv manifest/install lock, Python/`uv` provisioning, and bridge script staging.
  - `sidecar/process.rs` (510L): `SidecarTokenFile`, `parse_ready_line`, `SpawnGate`, tracked child spawning, readiness/healthz handshake, and shutdown fencing (`live_running_endpoint`).
  - `sidecar/transport.rs` (244L): authenticated loopback HTTP/WS transport, tailnet endpoint gating, error-code mapping, and device discovery.
  - `sidecar/backend.rs` (367L): `PhysicalIosBackend` trait implementation for `SidecarBackend`.
- **Split `native_backend.rs` (1,442L -> 404L) into 4 child submodules** under `crates/goat2-host-device/src/physical_ios/native_backend/` (preserving all `pub`/`pub(crate)`/`pub(super)` surfaces consumed by `native_backend_uds.rs`, `native_backend_media.rs`, `native_daemon.rs`, and test modules):
  - `native_backend/discovery.rs` (207L): device discovery, stale-lease reclaim check, and deduplicated Developer Mode probes (`evaluate_developer_mode_probe`, `check_cached_developer_mode`).
  - `native_backend/observe.rs` (299L): foreground/input-foreground, screenshots, observe, `wait_stable`, `wait_auth`, `ax_elements` (`record_receipt_developer_mode`, `verify_pixels_allowed`).
  - `native_backend/input.rs` (372L): adapter control lease acquisition, `dispatch_live_event`, `send_tap_with_dwell`, `dispatch_hid_command`, `dispatch_swipe`, and app launch.
  - `native_backend/backend.rs` (378L): `PhysicalIosBackend` trait implementation and lifecycle/cleanup operations for `NativeRustIosBackend`.
- **Replacement Check**: All replaced inline boilerplate helpers have 0 remaining production consumers and were deleted in place.
- **C4 Cross-Model Review (`anthropic/claude-opus-5-6`, `high`, 2026-12-29)**: Returned `PASS WITH NITS` (0 P0, 0 P1, 0 P2, 4 P3). Addressed P3 #1 (accurate scope wording), P3 #2 (tightened internal visibility in `sidecar/process.rs`), and P3 #4 (this devlog entry). Recorded P3 #3 (pre-existing `status` fallback test gap in out-of-scope `native_daemon_tests.rs`) under Open Gaps.

## Active Branches/SHAs

| Branch | Owner | Scope | Tip SHA (date) |
|---|---|---|---|
| `feat/device-physical-ios-sidecar-native-splits` | device physical iOS split lane | `crates/goat2-host-device/src/physical_ios/{sidecar.rs,sidecar/*,native_backend.rs,native_backend/*}` + devlog | `7055bc7327757c1820c7f5132c2d895a1900b42d` (Rust split, 2026-12-29; followed by devlog commit) |

## Verification Proofs

Observed now on `7055bc7327757c1820c7f5132c2d895a1900b42d` (and re-verified on the devlog HEAD commit):

- `cargo fmt --all -- --check` -> pass (exit 0).
- `CARGO_BUILD_JOBS=2 cargo clippy --locked --all-targets -p goat2-host-device -- -D warnings` -> pass (0 warnings/errors).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked -p goat2-host-device` -> pass (`560 passed; 0 failed; 1 ignored`; 0 doc-tests).
- `CARGO_BUILD_JOBS=2 RUST_TEST_THREADS=4 cargo test --locked --no-default-features -p goat2-host --test vault_fence_starts` -> pass (`1 passed; 0 failed`: `every_program_start_has_a_reason ... ok`).
- `pnpm check:ratchets` -> pass; `rust-file-lines-over-1000` dropped by 2 from `100 / 118` to `98 / 118`.
- `python3 scripts/check-layers.py --manifests` -> pass (`80 crates, 0 without a layer, 0 layer violations`).
- `node scripts/check-discipline.ts origin/goat2 HEAD` -> pass (`0 finding(s)`).
- `.dSYM` bundle count under `target/debug/deps/` -> `0`.

`NOT RUN:`
- `cargo test --locked -p goat2-host --test vault_fence_starts` with default features (`semantic-onnx` / ONNX runtime links `-lstdc++`, which fails on this Linux build VM because `libstdc++-dev` / `build-essential` is not installed and toolchains are owner-only per `AGENTS.md`); verified with `--no-default-features` instead, which exercises the exact `vault_fence_starts` integration test without changing the scanner behavior.
- Windows cross-lint (`cfg(windows)` paths checked by inspection only).
- `goat2-host-skills` and `goat2-engine-api` source-scanner tests.
- Live hardware verification on a physical iPhone.

## Open Gaps

- **P3 (pre-existing, out of write scope)**: `crates/goat2-host-device/src/physical_ios/native_daemon_tests.rs` tests the `lock_state` probe path of `check_open_readiness` but lacks a direct unit test for the `status` fallback when `lock_state` returns `method_not_found` and `status` reports Developer Mode disabled (`native_backend/discovery.rs`). Next step: add a targeted test in `native_daemon_tests.rs` in a follow-up PR.
