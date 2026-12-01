# Computer use engine (lane P3-U)

The app engine behind `screen.app` (P3-S's frozen AppEngine port, `crates/goat2-host/src/screen/app_port.rs`) is `crates/goat2-host/src/cua/engine.rs` (`CuaAppEngine`), installed by `server.rs` on macOS for real hosts (`HostOptions.app_engine`). It drives goat-cu's pinned cua-driver (cua-driver-rs-v0.69.0-goat.1, bundled beside goat2-host) and v1's desktop engine ported line by line in `cua/desktop/*` (slices 4a, 4b).

## One call

1. The dispatcher (P3-S) checks the target ref, the 16-call cap and the deadline, then calls `readiness` once per cell and `call(ctx, method, args)`.
2. `readiness`: macOS, a bundled driver, and the permissions check (`cua/status.rs`, the same identity rule as Settings > Permissions); NotReady answers `computer_use_permission_missing`, `computer_use_identity_unverified`, `computer_use_driver_missing` or `computer_use_unavailable` with a fixed next step. Cached 10 s.
3. One app call at a time per host (an async mutex: the driver serves one input at a time).
4. Targetless calls: `list_apps` / `list_windows` (rows held by other threads marked, v1 withHolders) and `bind_app` (v1 bindApp's matching; the dispatcher mints the targetRef from the `binding` answered).
5. Bound calls find the bound window by `ctx.target_ref` id and `ctx.binding` (the only window identity); a binding the engine never answered, or another window, is `stale_reference`, nothing sent.
6. **Approval gate** (bind of a named app, every bound call): Allowed goes on; Denied is `app_denied`; GOAT itself and protected apps are `app_excluded`; no answer opens one needs-you approval per thread, run and app (`cua/desk.rs`, `RequestKind::Approval`, person-only) and refuses `app_needs_approval`, nothing sent; the next call reads the answer from the thread log. Scopes: docs/parity/computer-use-approvals.md.
7. **Manifest**: the driver runs with a capability manifest admitting exactly the approved apps' bundle ids; a newly approved app restarts it with a new manifest (v1 did the same), retiring every bound window's driver-held reads. The driver refuses any app outside the manifest itself (`bounded_resource_outside_manifest`).
8. **Pause and lease gate** before an input (`cua/leases.rs` admit): `screen_paused` (a person used the screen) and `app_busy` (another thread's lease), nothing sent.
9. Inputs go through v1 prepareDesktopInput (input guards, strict guards, forwarded arguments), withoutWindowWatch on macOS and applyDesktopPointerArgs (element centers, window points and screenshot pixels resolved and bounds-checked against the bound window), then the driver; invoke_menu checks and admits its path (v1 validateMenuInput) and goes the same way; the driver's own verdict sets the effect (refused = NotSent, unverifiable = Unknown, else Started). A driver error after dispatch is `unknown_outcome` (v1 markUnverified), never nothing sent.
10. Errors cross the port as static code, message and next step (owner rule); the driver's own words go to the host's debug log only.

## Approval desk details
- Approval kind (E2 review P1 on 404f7bc0): the desk's request is a RequestKind::Approval, which only a person can answer (bot::decisions::human_required); the parent agent's decision.answer is refused human_required (tests/bot_runtime.rs a_computer_use_app_approval_is_answered_only_by_the_person). Outcomes: Accept = Allow once, AcceptForSession = Always allow for this conversation, Decline = Deny; cancel / withdrawn / the run's end decide nothing, and the next call opens a new attempt.

## launch_app

launch_app takes the app's bundle_id, asks its approval and admits it like bind_app, passes the pause and lease gate, and runs v1 makeLaunch (DesktopLaunch.ts); with bind: true the engine records the window it opened and answers {binding: {pid, windowId}} for the dispatcher to mint the targetRef. Live: Calculator launched and bound, then observed (calculator_launch_through_the_engine).

## Screenshots

screenshot reads the bound window with a picture (v1 runDesktopObserve with capture) and returns it beside the value as an AppImage whose image_ref is the value's imageRef. The AppImage obligation (owner ruling): the host asks macOS (HIToolbox IsSecureEventInputEnabled) before and after the capture and refuses secure_input_active, nothing sent, while any secure field or secure input mode is on; the driver's own secure_input_active / secure_field refusals (v1) apply on top. Secure input is sampled every 5 ms for the whole capture (SecureWatch), so a secure field focused for a moment between the checks still drops the frame. The rest of the obligation holds by how the pinned driver captures (goat-cu 47b4f00f rust/crates/platform-macos/src/capture.rs:828-829): the frame is ScreenCaptureKit's desktop-independent-window filter on the bound window only, so no other window (capture-excluded, security prompts, password vaults) can be in it; macOS draws an unfocused secure text field as bullets, so it is masked at the source; the manifest never admits the protected/excluded apps. A private pause does not exist yet; when the human-input pause lands, screenshot is refused while it holds. Live: an osascript dialog with a hidden answer turns secure input on and the screenshot is refused (no_picture_while_a_secure_field_is_focused). A successful picture needs Screen Recording for the app running the test (textedit_screenshot_through_the_engine; NOT RUN on the lane machine, whose agent shell has no Screen Recording: the driver answers that neither tree nor screenshot succeeded); the Dev app with its grants proves it at acceptance.

## Proven

- Unit tests (no driver): readiness without a driver, typed refusals, stale bindings, the approval gate's ask / allow once / deny paths, error effects.
- Live (`cua::engine::tests::textedit_through_the_engine`, ignored by default, real driver): list apps and windows, bind a TextEdit window (approval asked first, driver restarted with TextEdit admitted), observe its tree, type into it in the background: driver verdict confirmed, value read back.

## Not yet (typed refusals, NotSent, until the next slices)

- select_text, verify_state; hover (no move_cursor in the pinned driver); list_menu_bar_extras stays refused (manifest).
- runInputWithEvidence (verify reads around an input, window diffs), CellWindowTracker per cell, sheet follow.
- Human input reports feeding the screen pause, and its "Paused, you used the screen · Resume" UI; Stop / Stop all releasing leases and approvals; background runs counted as screen-taking; Always allow persisted across restarts; batches.
- Keynote acceptance on juns-macbook-pro ("tab + Keynote in one cell").

