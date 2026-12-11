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

- `ax_press` with a label or index (no `refId`) no longer fails in native mode with
  `ax_press requires refId in native mode`. `phone_use::resolve_action_command` binds the press to the element in
  the observation the caller authorized (`ax_press_target`, matching the Python bridge: the first element at the
  index, or whose name equals the label trimmed and case-insensitive; the name is the label, or the text when the label
  is empty; observations never carry a secure field's value). The native backend then taps that ref like any `refId`
  press, with no observation of its own, behind the same expected-observation, policy and foreground checks. A label or
  index that matches nothing in that observation gives `not_found` in native mode; with no observation at all it is
  `stale_screen`. The Python bridge still matches the label or index itself and ignores the bound ref.
- A press by ref acts only on the screen the caller observed (this also fixes the existing `refId` wrong-target case).
  The service passes that observation (id and elements) to the backend through the internal
  `PhysicalIosBackend::send_authorized_input` seam; the default calls `send_input`, so the Python and test backends
  are unchanged and the agent wire contract is the same. The native backend keeps its newest observation's snapshot
  and detail (from `foreground_state` and `observe`; forgotten when an observation has no snapshot). Before the tap
  it requires the newest snapshot to be the authorized one, or its accessibility screen to be the same as the
  authorized one (`same_screen`: every accessibility element in order is `same_element`, meaning same ref, same name
  as a press selects it (the label, or the text when the label is empty), same text (observations never carry a secure
  field's value), same role, and same place within 1% of the screen). Anything else fails closed: the press is refused with
  `stale_screen` and nothing is tapped. Comparing the whole screen also catches a change around the target, such as
  two rows with identical "Delete" buttons that swap, or a recipient that changes from "Alice" to "Bob" next to an
  unchanged "Send". Before, the service's foreground check re-observed before each
  action and native tapped the caller's old `@eN` on that newer snapshot, so a changed screen could turn "Allow" into
  "Delete". The cost: any other change on screen between the caller's observation and the press (live content, a new
  row) also gives `stale_screen`, and the caller observes again.
- Earlier review rounds rejected three versions. The first re-observed inside the native backend: it chose the element
  on a newer screen than the caller authorized, after the service's policy checks. The test now proves a label or
  index press observes no more than a `refId` press (that first version took 2 observations against 1). The second
  bound the ref but still tapped it on the newer snapshot. The third compared only the target's label, role and place:
  an unlabelled button chosen by its text could change from "Allow" to "Delete", and a swapped row kept an identical
  "Delete" at the same ref (`native_ax_press_refuses_a_changed_text_target_and_a_swapped_row` failed on it). The
  fourth ignored labelled values, so a recipient could change next to an unchanged "Send"
  (`native_ax_press_refuses_when_a_labelled_value_around_the_target_changed` failed on it).
- Unix extraction of `bridge_script.py` needed no change. The device service factory builds `SidecarBackend` only
  when native is not selected (`device/service_build.rs`), and the script is written only by
  `SidecarBackend::ensure_installed` when the Python sidecar starts (`sidecar.rs`). The `include_str!` embedding
  stays because the Unix opt-out still runs the script.

## Proof

- RED on origin/goat2: `cargo test -p goat2-host-device --lib native_ax_press` fails three ways: a label press with
  `InvalidInput("ax_press requires refId in native mode")`; a `refId` press on a changed screen succeeds (left: None,
  right: `stale_screen`); a label press without an observation gives `invalid_input`.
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

Still open: a coordinate tap (`tapRef` is turned into the element's center from the caller's observation) is not
checked against the newer screen; the screen can also change in the moment between the check and the tap.
