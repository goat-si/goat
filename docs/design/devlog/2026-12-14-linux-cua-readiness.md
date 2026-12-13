# Linux computer use after a desktop restart

## Baseline and plan

On Ubuntu 24.04.4 at `3d207004354c`, the host's real status probe returned Ready with an unused local X display, an Xvfb session with no usable X authority, and a nonexistent Wayland socket. An unrelated non-Unicode environment value caused a panic. The environment gate at `crates/goat2-host-cua/src/cua/permissions/linux_preflight.rs:595–606` checked names, and `engine/app_engine.rs:391–399` reused the previous answer for ten seconds before running it.

Keep the existing typed refusal codes. Check the selected local endpoint before cache reuse, let the driver's X11 result decide access, and use the existing fenced restart when the server disappears or changes. An independent Astra plan review identified a fast rebind without a failed check in between. The revised plan covers this case with a running driver.

## Linux observations

`scripts/fetch-cua-driver.sh` verified `0.73.1-goat.13` (source pin `d81cd27af48156c33b9e59cfe9f1ba86ffe60cda`). On a private Xvfb display and session bus, two X11 runs around stale, denied, headless, missing Wayland and mixed probes gave seven clean driver EOF exits. The driver returned `x11=false` for the denied and stale X displays. It returned `wayland=true` even when the named socket did not exist.

Both `xdotool getdisplaygeometry` and `xrandr --current` agreed with the driver's 1280×800 display at 1×. A local Electron 45.5 fixture exposed a button through AT-SPI and a 640×400 window at (110, 80). Decoded captures measured 640×400 for the scaled desktop and 320×200 for the window. The isolated fixture used `--no-sandbox` because its unpacked Chromium sandbox helper lacked the required ownership. No real app profile was used.

Separately, four calls to `get_desktop_state` with `max_image_dimension=640` on an empty grayscale Xvfb root failed with `unsupported color type for resize: L8`. All four corresponding 1280 requests succeeded. Reported to the driver lane via origin. The pin stays unchanged.

## Implementation and checks

The branch fast-forwarded to `9c0b9e1923ac` before the first commit. The Linux host checks the selected local socket before using a cached Ready and before single and batched driver calls. It compares the listener process and filesystem identity. Loss or replacement invalidates readiness and schedules the existing fenced restart. Remote X relies on the driver's connection result. An abstract-only server rebound by the same process has no filesystem identity to distinguish it.

Grok's plan review identified the screen child's per-cell Ready reuse and the old unset-only recovery text. Both plan reviewers passed the amendments. The regression run `cargo test -p goat2-host-cua linux_display_ --quiet` first failed three cases on the original code, covering mismatched capture, driver denial and continued use of the old driver. The new checks also cover abstract X sockets, Wayland selection, malformed unrelated environment bytes and batch refusal. The full suite caught a missing “nothing was sent” assurance in the revised next step. Restored that wording.

A scratch client calling the public engine readiness method against the pinned driver returned Ready after Xvfb stopped on the baseline. The changed host returned `display_unavailable`, then Ready after starting a new server at the same address. All ten isolated cases returned the expected code, including an unauthorized X connection, absent session bus, headless, mixed and disabled native backend.

### Review repairs

Astra reviewed `97dee387fe` and found three races. Bind the single-owner permission result to the desktop that ran it, pass that same allowlisted session through driver startup even if the user manager changes display, and recheck before the input RPC and any safe retry. Tests join a held answer, change the service selection between readiness and launch, and take the socket down inside the batch audit. Boxing the scoped startup future removed a debug test stack overflow. During parallel testing an abstract listener could briefly remain open after drop across a fork. The fixture now shuts down the listening socket before closing the descriptor.

Astra's second pass on `2874d3071b` found two related interleavings. A newly admitted display must not allow a pending batch through the old driver, and preflight must interpret the driver's answer against the probed environment. The regression now completes readiness on the replacement display during the first audit write and checks that no `run_steps` reached the old driver. It also changes systemd selection from mixed XWayland to native Wayland inside a denied permission probe. All seven focused display tests passed after both corrections.

## Verification at `ebaa391b87`

- `cargo test -p goat2-host-cua` passed 943 tests with zero failures and 10 ignored. Ran four ignored tests separately on an isolated display. The real driver probe, desktop app enumeration, X11 input monitoring, and X11 server loss all passed.
- `RUST_TEST_THREADS=4` with four concurrent copies and low-priority CPU load on all 16 cores passed 50/50 runs of the fake-driver restart and concurrent batch audit test. All load workers were reaped.
- The Rust host started the pinned driver three times over stdio and three times as an embedded daemon. All six X11 permission checks and shutdown confirmations succeeded. No driver PID remained.
- On a private GNOME Shell 46 virtual Wayland monitor the host returned `wayland_backend_disabled` with the backend off, Ready with it enabled and `display_unavailable` after the compositor exited. D-Bus introspection confirmed ScreenCast and RemoteDesktop. An early teardown during portal startup produced a portal assertion. Repeating after the interfaces were present completed cleanly.
- `cargo fmt --check`, `cargo clippy -p goat2-host-cua --all-targets -- -D warnings`, `pnpm check:ratchets`, `cargo metadata --format-version 1 --no-deps | python3 scripts/check-layers.py` and `node scripts/check-discipline.ts origin/goat2 HEAD` all passed. The layer check covered 65 crates. No host-core changes or dSYM bundles. The largest touched Rust file has 959 lines.
- NOT RUN: Interactive Wayland consent and capture after approval. The probe checked availability without requesting a grant.
- NOT RUN: Six ignored macOS-only tests on this Linux host.

## Conflict resolution with Windows restart recovery

Merged `goat2` at `02c9b890c6ef` into the PR branch at `44c6448a7040` following the repository's open-PR history rule. In `crates/goat2-host-cua/src/cua/engine/app_engine.rs`, Linux records the admitted display and Windows retains #5980's immediate re-probe after DriverUnavailable. Preserved both platform tests in `engine/tests/readiness_snapshot_tests.rs`. Compared the desktop capture and retry paths against the new base and found no changes.

On the resolved tree, `cargo test -p goat2-host-cua --lib -- linux_display_ linux_session_ desktop::observe::resilience` passed all 13 selected tests including the four capture retry tests. `cargo test -p goat2-host-cua --quiet` passed 959, failed zero and ignored 10. `cargo fmt --check` and `cargo clippy -p goat2-host-cua --all-targets -- -D warnings` exited zero.
NOT RUN: Native Windows-only tests on this Linux host. The PR Fast Windows Rust check verifies cross-compilation.
