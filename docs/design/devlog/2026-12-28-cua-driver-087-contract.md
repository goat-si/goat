# cua-driver 0.87: the goat2 side

## Goal

goat2 runs with the pinned cua-driver 0.79.2-goat.7 as before, and with a driver of the 0.87 generation as soon as the pin moves. The pin itself is not changed here.

## Baseline & Audit Evidence

Baseline `a28ee6ecf0`. Observed on 2026-12-28 with the released Linux x86_64 binaries of 0.79.2-goat.7 and upstream 0.87.0, started the way the host starts them, and read in the upstream sources at `cua-driver-rs-v0.79.3` and `cua-driver-rs-v0.87.0`:

- 0.87.0 exits at the start when the capability manifest names a tool it does not have. The old manifest stopped it at `menu_bar_extras`.
- 0.87.0 has no `verify_state`, `run_script`, `get_guide`, `page`, `zoom`, `move_cursor`, `right_click` or `set_agent_cursor_*`. It has `hover`, `set_agent_cursor` and `click` with a `button`. `start_session` refuses `cursor_theme` and `cursor_motion`.
- 0.87.0 reads its manifest once. Reloading a rewritten manifest is GOAT's own addition to the driver.
- trycua/cua#10593 changes `mcp --socket` only without `--embedded`.
- `CUA_DRIVER_RS_ENABLE_WAYLAND` unset means X11 at 0.79.3 and native Wayland on most compositors at 0.87.0. `0` means X11 in both.
- A window read retires the element tokens that the same driver session read before.

## Decisions

- The host runs one exact driver version, so the version picks the tool set (`ToolSet` in `crates/goat2-host-cua/src/cua/manifest.rs`). From 0.87.0 on, the first manifest names only tools the upstream release has. `menu_bar_extras`, `select_text` and `type_secret` join it after the start when a GOAT build lists them.
- goat2 keeps its own tool names. `crates/goat2-host-cua/src/cua/driver/tool_names.rs` translates names and arguments where a call leaves the host, and the manifest gate judges the translated name.
- Only a `-goat.` build counts as reloading its manifest. Any other build restarts when another app is approved.
- The host judges `app.verify`, `app.verifyState` and `app.waitFor` itself (`desktop/window_check.rs`, `desktop/wait.rs`), with the rules the driver used. These reads use a session of their own, so the agent's element refs stay valid. The evidence label `verify_state:<status>` stays, because agents see it.
- With screen capture off, a wait is refused a window read unless the driver is known not to read pixels. That is the rule `app.observe` already had. It is asked before every read that is sent, a repeated one included, because the person may turn capture off while a wait runs.
- The timeout of a wait decides when it stops polling, and does not cut a read short. `app.verify` allows 60 ms, which a slow window read alone can exceed, so its confirming read may end later. The deadline of the call still bounds it.
- `set_value` carries `delivery_mode: "foreground"` only when the lease grants it and the running driver lists the field.
- The remote guard now lists what a remote caller may name. Before, it listed what was blocked, so an unknown tool passed it.
- In a Wayland session the driver is always told which backend goat2 chose. goat2's choice is unchanged: X11 when `DISPLAY` is set.

The tab API has a `verify_state` operation of its own in `crates/goat2-host-screen/src/direct_cdp/`. It never reached the driver and is unchanged.

## Verification Proofs

The regressions failed before the change (five in `engine/tests/driver_087_tests.rs`, then the screen capture and Wayland tests on their own) and pass after it. `the_released_087_driver_takes_goats_manifest_and_cursor_calls` starts the real 0.87.0 binary when `GOAT2_CUA_DRIVER_087` names it, and passed under Xvfb. The pull request lists the final gates.

NOT RUN: macOS and Windows, native Wayland, and an app driven end to end by a real 0.87 driver through the engine.

## Open Gaps

For the commit that moves the pin:

1. The GOAT build of 0.87 has to keep the manifest reload. Without it every newly approved app restarts the driver.
2. `zoom` has no counterpart in 0.87.0 and is refused before anything is sent.
3. Upstream's `run_steps` has no `app_scope`. Its steps go out one by one unless the GOAT build keeps the field.
4. `driver_version_confirms_no_implicit_ocr` names audited versions. The new one has to be audited, or list `include_ocr`, for reads with screen capture off.
5. Using native Wayland beside an X server is a separate decision. The preflight and the driver switch have to change together.
