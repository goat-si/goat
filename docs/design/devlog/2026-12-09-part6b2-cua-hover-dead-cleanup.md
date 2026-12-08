# Part 6B-2: app.hover(), dead driver tools, dead Windows C# helper

Lane `goat2_part6b2_cua_hover_dead_cleanup`, base `origin/goat2` @ `6c49e20b8f`.

## P: plan

### 1. `app.hover()` wiring contract (as planned; not shipped, see A)

| Layer | Path | Before | After |
|---|---|---|---|
| Cell API | `crates/goat2-screen-cell/src/prelude.js` `common.hover` | apps throw `unsupported`, nothing sent | apps send `hover` (implicit observe for named targets, like `click`); tab path unchanged |
| Relay / port | `crates/goat2-host-screen/src/screen/app_port.rs` wire `hover` -> `AppMethod::Hover` | wired | unchanged |
| Engine | `crates/goat2-host-cua/src/cua/engine/call.rs` `AppMethod::Hover` -> `input(.., "move_cursor")`; batch preflight maps it too | wired | module doc in `engine/mod.rs` corrected |
| Driver ceiling | `manifest.rs::ALLOWED_TOOLS` has `move_cursor` | allowed | unchanged |

Red first: `crates/goat2-screen-cell/tests/review_regressions.rs` `v1_app_verify_and_unsupported_hover` pins the refusal; it becomes a test that an app hover sends `hover` with the aimed target.

### 2. Dead driver tools in `ALLOWED_TOOLS`

The host is the driver's only MCP client: only `crates/goat2-host-cua/src/cua/driver.rs` starts the helper with `--mcp` (or the driver directly), and every call goes through `CuaDriver::call_raw` / `call_envelope` (`driver/calls.rs`). Senders found: literal `call_envelope`/`call_raw` tools, the `input_tool` map plus `invoke_menu`/`select_text`/`move_cursor`, `.request("launch_app"|"list_windows"|"verify_state")`, typed cursor calls (`start_session`, `set_agent_cursor_*`), `zoom`, `menu_bar_extras`, `check_permissions`, `run_steps` (press-key batch, nested steps are input tools). The Swift helper only originates `list_apps` and `get_window_state`.

No production code sends these 15 (they appear only in classifier tables `leases.rs`, `input_log.rs`, `lease_messages.rs`, `overlay.rs`, `guards.rs`, `target_points.rs`, `driver_outcome.rs` and tests):
`health_report`, `get_guide`, `get_screen_size`, `get_cursor_position`, `get_accessibility_tree` (served by `get_window_state`), `double_click` (clicks use `click` + `count`), `hotkey` (chords use `press_key`; only the ignored live test `crates/goat2-host/tests/cua_live_textedit.rs` calls it), `kill_app`, `set_window_frame`, `run_script`, `end_session`, `get_session`, `list_sessions`, `get_agent_cursor_state`, `get_config`.

They move to `EXCLUDED_TOOLS` with a reason, so `pinned_tools_are_partitioned` keeps covering the pinned driver list. The v1 golden test keeps comparing against v1's full tool list, read from the fixture. The classifier tables stay: they describe driver tools and cost nothing.

### 3. Dead Windows C# helper

`apps/desktop/native/computer-use-helper-windows/` (3,585 lines C#) is never built, packaged or tested: no workflow, script, package.json or packaging config names it, and `HelperApp::at_with_mode` returns `None` on every non-macOS host (`crates/goat2-host-cua/src/cua/driver/helper_app.rs`), so a Windows host always runs `cua-driver.exe` directly (`mcp --direct --embedded`). The only mention elsewhere is a doc comment in frozen v1 code (`packages/v1/shared/src/computerUseWindows.ts`, out of this lane's scope). The manifest's protected-app entry `goat computer use.exe` stays (v1 parity, golden fixture).

## A: pre-build audit (Codex gpt-6.1-terra, high)

FAIL on item 1, PASS on items 2 and 3. Both hover P1s were confirmed in source:

- The engine sends app hover as a window-scoped `move_cursor`. `build_forwarded_input` sets `target: {kind: "window"}` (`crates/goat2-host-cua/src/cua/desktop/input_plan.rs`) and strips `element_token` for `move_cursor`, so an element target reaches the driver with no point.
- A window-scoped `move_cursor` moves only GOAT's cursor overlay, never the person's pointer (`crates/goat2-host-cua/src/cua/input_log.rs` `moves_pointer`; `docs/parity/cursor.md` R15). An app therefore never sees a hover, and its hover-only controls never appear.

Decision: `app.hover()` keeps its refusal. Removing the guard would report `confirmed` for a hover that never happened. A real app hover needs a separate design: resolve the target to screen coordinates, move the real pointer on the primary desktop under foreground approval and a desktop lease, and verify with a live driver. The engine module doc now states this; it previously claimed the engine refused hover.

Open finding for the coordinator: the legacy raw form `screen.hover({...})` from the prelude's raw method list can still reach `AppMethod::Hover` with an app target and report an overlay-only move as done. This lane does not change that path.

Coordinator cross-check (cc-03): `start_session` is sent by `cursor_sync.rs` and stays allowed; it was never on the removal list. The three tools beyond the brief's estimate of 12 are `get_accessibility_tree` (served by `get_window_state`), `double_click` (clicks send `click` with `count`) and `hotkey` (only the ignored live probe calls it; the probe now grants it to itself).

## B: build

- Red first: `manifest::tests::production_manifest_grants_only_tools_goat_sends` failed on `health_report` before the change and passes after.
- `ALLOWED_TOOLS`: 15 tools moved to `EXCLUDED_TOOLS` with "not sent" reasons. The production manifest no longer carries a `terminate` grant, because `kill_app` is gone.
- `matches_v1_typescript_on_a_real_listing` reads v1's tool list from the golden fixture, still checks byte-identical output, and asserts that the difference is exactly the two 0.69 additions plus excluded drops.
- `crates/goat2-host/tests/cua_live_textedit.rs` (ignored, real desktop) grants `hotkey` to its own probe manifest.
- Deleted `apps/desktop/native/computer-use-helper-windows/` (7 files, 3,585 lines).
