# Device: native physical iOS ax_press by label and index (Part 6, PR-075 option C)

## Audit (why the Python bridge stays)

`crates/goat2-host-device/src/physical_ios/bridge_script.py` (4,103 lines) speaks protocols that need the pymobiledevice3
library: the iOS 17+ RSD and userspace tunnel, lockdown over usbmux, CoreDevice HID, display, screen capture, screen
stream, app and pasteboard services, the DVT AccessibilityAudit, installation proxy, SpringBoard, screenshot and power
assertion. A faithful pure-Rust replacement in this crate is not one bounded change. The pure-Rust backend
(`native_backend*.rs`, the external `agent-iphone` daemon through `goat2-phone`) is already the Unix default.
Python remains the Windows path, because the daemon transport is a Unix socket and `goat2-phone`'s socket client has
`cfg(not(unix))` stubs. It is also the opt-out (`GOAT2_LEGACY_PYTHON_IOS=1` or `GOAT2_NATIVE_RUST_IOS=0`).
The owner chose option C: close the native parity gap, keep Windows and the opt-out.

## Change

- `native_backend.rs`: `ax_press` with a label or index (no `refId`) no longer fails with
  `ax_press requires refId in native mode`. The backend observes once, selects the element the way the Python bridge
  does (`ax_press_target`: the first element at the index, or whose name equals the label trimmed and
  case-insensitive; the name is the label, or the value when the label is empty, never a secure field's value), and taps
  that element's ref against the fresh snapshot. No match returns `not_found`; nothing to resolve returns
  `invalid_input`. A `refId` press is unchanged.
- Unix extraction of `bridge_script.py` needed no change. The device service factory builds `SidecarBackend` only
  when native is not selected (`device/service_build.rs`), and the script is written only by
  `SidecarBackend::ensure_installed` when the Python sidecar starts (`sidecar.rs`). The `include_str!` embedding
  stays because the Unix opt-out still runs the script.

## Proof

- RED on origin/goat2: `cargo test -p goat2-host-device --lib ax_press` failed with
  `InvalidInput("ax_press requires refId in native mode")`.
- GREEN: `cargo test -p goat2-host-device physical_ios::`: 113 passed, 1 ignored (the real-daemon smoke test, which
  needs an `agent-iphone` binary). `cargo clippy -p goat2-host-device --all-targets -- -D warnings` and
  `cargo fmt --check -p goat2-host-device` are clean.

## Follow-up (option B, before deleting the Python bridge)

1. `agent-iphone serve` needs a Windows transport (a named pipe or loopback TCP with the token file). That binary is an
   external pinned release, so this is a release change first.
2. Give `goat2-phone`'s sidecar client and `native_daemon.rs` that transport behind `cfg(windows)`, and select native
   on Windows.
3. Prove it on a Windows host with a paired iPhone. Then delete `bridge_script.py`, `test_bridge_script_stream.py`
   and the Python launch in `sidecar.rs`, and move the web GHEV framing tests to the native stream.

NOT RUN: a physical iPhone press through the native daemon (no device attached to this lane machine).
