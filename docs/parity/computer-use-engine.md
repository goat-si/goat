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
9. Inputs go through v1 prepareDesktopInput (input guards, strict guards, forwarded arguments) and the driver; the driver's own verdict sets the effect (refused = NotSent, unverifiable = Unknown, else Started). A driver error after dispatch is `unknown_outcome` (v1 markUnverified), never nothing sent.
10. Errors cross the port as static code, message and next step (owner rule); the driver's own words go to the host's debug log only.

## Approval desk details
- Approval kind (E2 review P1 on 404f7bc0): the desk's request is a RequestKind::Approval, which only a person can answer (bot::decisions::human_required); the parent agent's decision.answer is refused human_required (tests/bot_runtime.rs a_computer_use_app_approval_is_answered_only_by_the_person). Outcomes: Accept = Allow once, AcceptForSession = Always allow for this conversation, Decline = Deny; cancel / withdrawn / the run's end decide nothing, and the next call opens a new attempt.

## Proven

- Unit tests (no driver): readiness without a driver, typed refusals, stale bindings, the approval gate's ask / allow once / deny paths, error effects.
- Live (`cua::engine::tests::textedit_through_the_engine`, ignored by default, real driver): list apps and windows, bind a TextEdit window (approval asked first, driver restarted with TextEdit admitted), observe its tree, type into it in the background: driver verdict confirmed, value read back.

## Not yet (typed refusals, NotSent, until the next slices)

- launch_app, select_text, invoke_menu, verify_state; hover (no move_cursor in the pinned driver); screenshot (the no-image-under-secure-input test comes first, owner ruling); list_menu_bar_extras stays refused (manifest).
- runInputWithEvidence (verify reads around an input, window diffs), CellWindowTracker per cell, sheet follow.
- Human input reports feeding the screen pause, and its "Paused, you used the screen · Resume" UI; Stop / Stop all releasing leases and approvals; background runs counted as screen-taking; Always allow persisted across restarts; batches.
- Keynote acceptance on juns-macbook-pro ("tab + Keynote in one cell").

