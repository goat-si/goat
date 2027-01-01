# Screen errors and receipts

For each error follow its `nextStep`. Delivery below concerns the failing call; an earlier call in the same cell may have landed even when this call sent nothing. Check `effectStarted`, `nothingSent`, `safety`, and every receipt before deciding. Never replay input that may have landed; observe first (on an app, a full `observe()` lifts a halted cell; a query or a page does not). Reads (`observe`, `waitFor`, `read`, `fetch`, `status`, `logs`, `list*`, `discover`) change nothing: a cut or failed read keeps `effectStarted: false` and `possibleCommit: false`, and may simply be read again. `tab.evaluate()` returns `evaluation_failed` when a JS exception is thrown inside the page; a refusal before it runs (`params_not_allowed`, or `redaction_refused` on `document.cookie` / `cookieStore` access) sent nothing (`nothingSent: true`).

## 2-Tier Refusal Policy (`RefusedResult` vs `ScreenError`)

- **OS & guard stops (ask person; throws `ScreenError`)**:
  - OS permissions & prompts: `accessibility_denied`, `screen_recording_denied`, `automation_denied`, `permission_denied`, Windows UAC/UIPI/Session 0 secure desktop, Linux Wayland desktop portal consent.
  - Human control & privacy surfaces: `user_in_control`, `user_intervened`, `stopped`, `stopped_by_person` / `input_cancelled` (physical `Esc`), `screen_locked`, `app_excluded` (including driver-enforced hard denylist `computer_denylist_refused`, Tier 1 HardBlock refusing capture, accessibility, and input on password managers, keychains, and OS security/privacy surfaces before dispatch), `private` (passwords, OTP, payment, passkey).
  - Confirmation & plan guards: `confirmation_required`, `plan_mode_read_only`, and explicit confirmation/plan-mode guards.
- **Tier 2 Operational & unknown/unmapped driver refusals (DO NOT STOP; pass-through `RefusedResult`)**:
  - Codes such as `driver_refused`, `not_editable`, `window_not_key`, `panel_key_not_bound`, `user_busy`, `input_busy`, `control_unsupported`, `background_unavailable`, `menu_item_disabled`, `stale_basis`, `inter_field_fresh_view_blocked` (re-observe before typing into the next field), `linux_hyprland_plugin_abi` / `linux-hyprland-plugin-abi` (Hyprland `>= 0.57` plugin ABI mismatch: report that the Hyprland plugin needs rebuilding while continuing via AT-SPI or `app.bringToFront()` when permitted), or **any unfamiliar/unmapped driver refusal code** return `{ ok: false, verdict: "refused", recoverable: true, effectStarted, nothingSent, code, refusalCode, recoveryAction, reason, nextStep, nextCall?, playbook?, retryAfterMs?, warnings?, result? }` non-throwing by default (pass `{ throwOnRefusal: true }` to opt in to throwing `ScreenError`).
  - Do NOT stop or escalate to the human: inspect `res.nextStep`, `res.nextCall`, and `references/playbooks/<res.playbook>.md` (when `res.playbook` is set), re-observe, and adapt with fallback strategies (click-then-type, `setValue`, `app.menu(...)` / shortcut, `app.press(..., { delivery_mode: "foreground" })` for keys only, or `await app.bringToFront()` -> act -> `await app.endForeground()` — under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`; never pass `click(t, { foreground: true })`). On Windows, modern non-HMENU apps (WinUI 3 / UWP / WPF / Ribbon / Chromium) can refuse `app.menu(...)` with `background_unavailable`; recover via UIA menu controls from `app.observe()`, keyboard shortcuts, or `await app.bringToFront()` -> act -> `await app.endForeground()`.
  - `menu_item_disabled` (`app.menu(...)` on macOS) is the exception to the foreground route: the item is off right now and the command did not run. Do not call `app.bringToFront()` or click the menu open. Observe, then use the window's own control for the same command, or set up the selection, focus or mode it needs and call `app.menu(...)` again. When the command still stays off, report that.

## Error codes (`ScreenRunErrorCode`)

- `invalid_argument`: invalid call, target shape, or options (for example an unknown option key, invalid modifier, or out-of-range `holdMs`/`amount`); nothing sent for preflight refusals; fix the argument and observe again.
- `unsupported`: the target cannot perform the requested operation (for example, tabs refuse `holdMs` and `delivery_mode`, apps refuse tab-only helpers, an app `hover` the app did not see answers a `RefusedResult` with `refusalCode: "hover_not_delivered"` (only GOAT's cursor moved, nothing was sent to the app; act on the hover-only control's element ref instead), file inputs require `tab.upload()`, `<select>` controls require `tab.select()`, and occluded browser targets require dismissing or scrolling past the blocking layer first; preflight refusals send nothing); otherwise check `effectStarted` and the receipt and use a supported screen action after observing.
- `unavailable`: surface or target is unavailable; check `effectStarted` and the receipt; if desktop input is busy or its lease cannot be checked, wait a moment and observe again before acting; otherwise observe again when available or ask the person.
- `target_missing`: target, element, or window not found; check `effectStarted` and the receipt (a launch may have started); follow `nextStep`: for an app, call `screen.discover()` and rebind with `screen.app({ bundle_id, window_id })`; for a tab element, observe and use its current number, wait for it with `tab.waitFor({ target })`, or narrow the selector.
- `target_ambiguous`: more than one target, process, window, or element matches; check `effectStarted` and the receipt; follow `nextStep`: for an app, call `screen.discover()` and rebind with `screen.app({ bundle_id, window_id })`; for a tab element, use its number from `tab.observe()` or a narrower selector.
- `ambiguous_target`: an app target tied to a label (`rowAnchor` / `nearLabel`) does not prove one control: the label is missing or shown twice, two controls are about equally near, the read was filtered or cut, or the control moved away from its label; nothing sent. Take a full `app.observe({ diff: false })`, then name the control by its number or `{ id }`, or use a label that appears once on its row. Never pick one of the matches at random. (Outside the `ScreenRunErrorCode` list, like the tab codes below.)
- `stale_reference`: observation, handle (`obs.ref(n)`), screenshot point, or target reference expired (or another thread or the person used that app since your last look; or a handle was copied instead of passed directly as the target argument, or `inter_field_fresh_view_blocked` fired because a fresh `await app.observe()` is required before typing into the next field); usually nothing sent, though a launch that already went out keeps this code; check `effectStarted` and the receipt, then observe again; for an app target its `nextStep` names why (an earlier turn, another run, a control change, lost permission, a replaced window) and the exact `screen.app({ bundle_id, window_id })` call; rebind a stale tab with `screen.tab(...)` and observe; when the person took control, wait until they hand it back.
- `blocked_url`: the person blocked this browser host for agents; a tab opened before a redirect reached the blocked host carries `effectStarted: true`; do not try another route to it, tell the person.
- `browser_surface_required`: `screen.app()` input aimed at a browser's web page or address bar, or at an element GOAT could not place (the message says which); nothing sent; use `screen.tab()` or `screen.openTab({ url })` for web pages; for a browser's own native dialog or sheet, observe it again and act on its current rows.
- `permission_denied`: authority or OS desktop permission refused (the desktop engine may also surface `computer_use_permission_declined` when the person declined computer use for the run); a refusal before dispatch sent nothing, while one seen after input went out keeps `effectStarted: true`; read the receipt, observe, and ask the person to grant the required permission.
- `user_interacting`: the person is using the target (including physical-idle refusal `foreground_user_active` when physical keyboard or pointer activity is detected); a refusal before dispatch sent nothing, while one seen after input went out keeps `effectStarted: true`; yield cooperatively (`await sleep(3000)` or wait for `retryAfterMs` until physical input is idle), re-observe, preserve any edits the person made, and never resend input that may have landed. On macOS a typing refusal with detail `dictation_active` means Dictation is listening: nothing was sent, so wait until it ends, observe, then type again.
- `screen_locked`: screen is locked; check `effectStarted` and the receipt, wait for the person to unlock it, then observe.
- `user_intervened`: explicit takeover interrupted control; check `effectStarted` and the receipt; wait for the person, then observe again.
- `stopped`: the person stopped computer use; check `effectStarted` and the receipt; stop computer use for this turn.
- `stopped_by_person`: the person pressed physical Esc (`input_cancelled` killswitch) or used Stop while this call ran; an input already sent may have landed, so check `effectStarted` and the receipt; do not retry and do not continue computer use in this turn.
- `deadline`: the call or cell ran out of time (the desktop engine may also surface `timeout`); check `effectStarted` and the receipt; observe again and never replay a possibly sent input.
- `resource_exhausted`: a runtime resource was exhausted; check `effectStarted` and the receipt; observe again before running a smaller cell.
- `runtime_unavailable`: the screen runtime could not start or is unavailable; check `effectStarted` and the receipt; stop and report the runtime problem.
- `downstream_failure`: the target or its host failed; check `effectStarted` and the receipt; observe again before deciding what remains.
- `unknown_outcome`: a dispatched operation's result is unknown (including when a follow-up step fails after an earlier dispatched call); for an input it may have landed, so observe again before sending anything again (on `screen.phone()`, this triggers `taint_abort` until a fresh `phone.observe()` clears it); for a read (`possibleCommit: false`) nothing changed and it may be read again. (JS exceptions inside `tab.evaluate()` return `evaluation_failed`, not `unknown_outcome`.)
- `source_limit`: cell source exceeds its byte limit; nothing sent by that rejected cell; shorten the cell and observe again if needed.
- `wall_limit`: cell wall-time limit reached; check `effectStarted` and the receipt; observe again before continuing.
- `call_limit`: cell call budget exhausted; check `effectStarted` and the receipt; observe again in a shorter new cell.
- `screen_busy`: another cell kept the desktop, the phone or this browser tab for 10 s, or every cell slot was taken; nothing sent. Looking (`observe`, `screenshot`, `list*`) never waits for another cell's input, so go on with that and send the input in a new cell.
- `panel_key_not_bound`: the driver could not safely bind a raw key to the active sheet, so nothing was sent. Observe the sheet and use an observed control by element number or id. Do not replay raw Return or Escape unchanged.
- `user_busy`: the user or desktop input lane was busy before this call could be safely delivered. Yield briefly, observe again, and retry once. Preserve user edits and inspect `effectStarted` before any retry.
- `pending_limit`: too many simultaneous pending calls; nothing sent for the rejected call; await earlier calls and inspect their receipts before continuing.
- `output_limit`: cell output exceeded its budget; check `effectStarted` and the receipt; observe again with less output.
- `text_limit`: a call's arguments exceeded their byte budget; nothing sent for the rejected call; pass smaller arguments, such as shorter text across calls.
- `tree_limit`: tree output exceeded its budget; check `effectStarted` and the receipt; observe again with a narrower read (`depth`, `within`, `query`, `interactiveOnly`, or `scope`).
- `image_limit`: image budget exceeded; check `effectStarted` and the receipt; observe again without a screenshot when possible.
- `live_children_limit`: too many live screen runtimes; nothing sent for the refused start; stop and report the resource limit.
- `stale_run`: the call belongs to an expired run or turn; check `effectStarted` and the receipt; stop and bind again in the active turn.
- `stale_target`: the binding belongs to an old target or turn; nothing sent for the refused call; rebind with `screen.app({ bundle_id, window_id })` or `screen.tab(...)` and observe again.
- `paused`: control is paused; check `effectStarted` and the receipt; wait for the person, then observe again.
- `private`: a private surface or field (password, OTP, payment, passkey, or a driver-denylisted app/surface refused with `computer_denylist_refused` -> `app_excluded`) is unavailable; nothing sent for the refused call; ask the person to handle it. On macOS `secure_input_active` means a password field or an app's secure mode is active somewhere on the Mac: reads and input can both be refused until it ends, so tell the person and wait.
- `security_prompt`: an OS security or permission prompt (UAC, polkit, keyring, SSH passphrase) is open, or on Linux could not be ruled out; nothing sent; ask the person to handle it.
- `cleanup_failed`: cleanup could not finish; check `effectStarted` and the receipt; ask the person to inspect the affected target.
- `context_reset`: not an error — a result's `truncated` list includes `context_reset` when the cell context was reset (a cut cell, or ten idle minutes) and saved declarations, bindings, `screen.state`, and `screen.values` were lost; bind again and observe again.
- `not_run`: an earlier call failed and this call was not dispatched; nothing sent for this call; inspect the first failure and observe again in a new cell. On a phone no read lifts the halt, so a new cell is always needed; `phone.releaseControl()`, `phone.releaseHid()` and `phone.emergencyStop()` still work in the halted cell.
- `script_error`: the cell's own JavaScript threw and nothing caught it, for example a typo or a call refused for its arguments; earlier calls keep their effects, so read the receipts and `value.partial`, fix the code, and observe before repeating input.

A cell error may say `First failure: call N ... (nothing sent)` or `(may have landed)`. This identifies the first failed call, not proof that other calls did nothing. Read the journal and observe before replaying earlier input that may have landed.

## Browser tab refusal codes

GOAT's browser can refuse a tab request with its own reason; the error's `code` is that reason and the call sent nothing (`effectStarted: false`), except for `navigation_failed` and `navigation_blocked` below. These codes are outside the `ScreenRunErrorCode` list above.

- `stale_generation`: the page your element numbers came from was replaced (navigation, reload, or a redaction reset). Rebinding with `screen.tab(...)` alone does not clear it: call `await tab.observe()` and act on the new numbers.
- `evaluation_failed`: a JavaScript exception was thrown inside `tab.evaluate(expression)` (NOT `unknown_outcome`). For a read-only expression nothing changed on the page; fix the expression (or wrap it in `try` / `catch`) and evaluate again. In `tab.waitForFunction()` it can also mean that the browser counted the expression as a side effect; some versions do so for `document.getElementById`, so use `document.querySelector('[id="..."]')` there.
- `redaction_refused`: sensitive page content, a filled secret, or a blocked `tab.evaluate()` expression accessing `document.cookie` or `cookieStore` was refused pre-execution (`nothingSent: true`, `effectStarted: false`). Do not repeat the same read or evaluation; check `await tab.status()`, observe a narrower non-sensitive `scope`, or ask the person to handle the page.
- `field_mismatch`: the target no longer resolves to a usable element (a selector or `role=` selector matched nothing, the observed element is gone, `tab.select` aimed at something that is not a select control, or a secret fill found no matching field). Observe again and use a current number or a narrower selector.
- `top_origin_mismatch`: a credential field is in a frame whose surroundings do not fit. Every page around a sign-in must be https and of its site. Every page around a card field must have the card's own origin and must itself have put the payment provider there. Nothing was typed and the `secretRef` still works. Do not repeat the fill: for a sign-in, open the frame's site in the tab itself, otherwise hand the step to the person.
- `card_form_unclear`: the page has a payment form in frames that observations leave out, and it is not clear which form takes this card. Nothing was typed and the `secretRef` still works. If the page was still loading, wait and try once more, otherwise hand the step to the person.
- `params_not_allowed`: the browser rejected the call's arguments, for example a wrong argument shape or order, text over the size limit, or a `tab.select` value or label that matches no option. Check the method signature (`tab.type(text, target)`, `tab.select(target, value | string[] | { value?, label?, values? })`), observe the control's options, and send corrected arguments.
- `ambiguous_option`: the `tab.select` label fits several options with different values, and nothing was chosen. Name the option by its value.
- `navigation_failed` (`effectStarted: true`): the page of `screen.openTab()` did not load, for example because nothing listens on that port, and the new tab is already closed. The cell goes on, so it can wait for a development server and open the page again. After repeated failures tell the person.
- `navigation_blocked` (`effectStarted: true`): GOAT's browser rules stopped the page of `screen.openTab()` from loading and the new tab is closed. Do not open it again or look for another address for it.
- `no_open_dialog`: `tab.dialog()` found no open JavaScript dialog. Call `observe()`: a `dialog` there waits for an answer, and an `alert()` that the browser already accepted is listed in `recentAlerts`.
- `upload_path_not_allowed`: the file is outside the thread's project, scratch and agent download folders. The home folder and personal folders such as Downloads or Desktop never count, even when the thread was opened there, and a path through a link counts as outside, so pass the file's real path. Otherwise ask the person to open the thread on the project folder that holds the file, or to upload it themselves.
- `restricted_url`: the address is not in plain form (a `user:password@` part, a percent-encoded or dot-edged host, an IPv4 address that is not four decimal numbers, an IPv6 zone id, a host IDNA rejects, or a scheme other than http(s) and `about:blank`), or it is a browser extension store or password-manager vault; a tab on one of those takes only `close()` or `goto()` elsewhere. Pass the plain address; never retry another spelling of a refused site.
- `auth_wall` (`needsHuman: true`): the tab is on an identity-provider sign-in or consent page, an OAuth or SAML request, or a CAPTCHA or bot challenge. Every call that could act on the page (click, type, press, setValue, select, drag, upload, evaluate, waitForFunction, dialog, route, clearStorage) is refused there; observing, reading, waiting and navigating are not. A CAPTCHA inside an ordinary page counts too, and while one shows hover, scroll, selectText and emulate are also refused. Ask the person to finish the step in the tab, then `observe()` again. Never type credentials into it or try to get around it.
- `read_only_origin` (`needsHuman: true`): the tab is on a payment or checkout page, which agents only read. Ask the person to complete the payment step.
- After a navigation, click or key press, the next call that could act on the page first reads the tab's status, so these refusals follow the page the tab is on now.

If an element-resolution failure happens after the input already started, the browser reports `unknown_outcome` instead; observe before sending again.

## Phone refusal codes & uncatchable `taint_abort` (`screen.phone()`)

- **Uncatchable `taint_abort`**: when a `screen.phone()` mutation returns `Unverifiable` or `Effect::Unknown` (`unknown_action_effect` / `unknown_outcome`), the host immediately aborts the cell with `abortReason: "taint_abort"` (`poisoned: true`), piercing guest `try / catch`. Subsequent mutations fail with `tainted_session` until a fresh `await phone.observe()` clears taint.
- **How to read a refusal**: `code` is one of the codes below, with `nothingSent: true` unless its entry says otherwise. Follow `nextStep`.
- **`rawCode` and `detail`** can carry the driver's own name for the same refusal. These names never arrive as `code`: `secure_screen_active` for `secure_screen_detected`; `missing_control_epoch` for `control_locked`; `no_active_snapshot` and `element_not_found` for `stale_reference`; `active_call_in_progress` for `incoming_call_active`; `device_lock_state_unknown` for `device_locked`; `blocked_bundle` for `hard_denied_app`; `foreground_unknown` for `foreground_app_unknown`; `accessibility_busy` for `uiautomation_busy`; `driver_busy` and `input_busy` for `device_busy`; `developer_mode_required` for `developer_mode_disabled`; `secret_not_found` and `secret_unavailable` for `credential_unavailable`; `wait_auth_not_pending`, `wait_auth_invalid_token`, `wait_auth_token_reused` and `wait_auth_intent_mismatch` for `wait_auth_expired`; `adb_unavailable`, `sidecar_abi_unsupported`, `sidecar_launch_failed` and `sidecar_provision_failed` for `phone_unavailable`.
- **Control and stops**:
  - `control_locked`: phone is read-only; call `await phone.claimControl()` (0 args) before mutating.
  - `control_lock_denied`: another thread or person holds the control lease, or the device is not open here; call `device.open`, wait for the holder, then claim again.
  - `stale_control_epoch`: the control lease expired or was preempted; re-claim via `await phone.claimControl()`.
  - `control_paused`, `device_paused`: paused. The message names the reason. After a person's pause, a takeover, an emergency stop or an unknown reason, wait until a person resumes it. For `sidecar_transition` (the emulator, simulator or connection failed) call `device.open` again. Then observe and claim again.
  - `emergency_stopped`, `phone_emergency_stopped`, `computer_use_emergency_stopped`: an emergency stop is active (the second one here, for a phone of another machine); the person resumes it.
  - `control_disabled`, `operator_only`: the person keeps this phone read-only, or only the human operator may control it; ask them.
  - `human_input_active`: a person is using the phone; wait `retryAfterMs`, then observe.
  - `device_support_disabled`, `device_agent_access_disabled`, `device_control_unapproved`, `phone_access_policy_unconfigured`: the host's device settings do not allow this; ask the person, or call `device.open` first.
  - `vault_fence`: this agent runs behind the Vault fence, and phones are not behind it. Do not retry here or on another machine; ask the person to do that step.
  - `policy_denied` and the fallback `phone_refused`: denied by a policy guard or for a reason the driver did not name; observe, and ask the person when the cause stays unclear.
- **Screen, app and element**:
  - `privacy_curtain_active`: privacy curtain is active. The message names why: GOAT's emergency stop, a protected step such as a secret fill, the phone paused in GOAT (the person resumes it in Devices), or the phone itself reporting a person or a protected step. `await phone.observe()` reports the same curtain as `privacyCurtainActive` (with `privacyCurtainTrigger` when GOAT raised it); continue once it is `false`.
  - `secure_screen_detected`, `protected_surface`, `secure_overlay_detected`, `sensitive_notification_shade`, `sensitive_window_visible`, `recents_sensitive_preview`, `approval_prompt_blocked`: a protected screen, preview, overlay or approval button; ask the person to finish or close it, then observe.
  - `hard_denied_app`: Phone Use never opens, reads or controls this sensitive app; the person handles it.
  - `ddi_not_mounted`: the iPhone's Developer Disk Image is not mounted, so its screen cannot be read or driven. This is neither a lock nor a privacy curtain; ask the person to let Xcode prepare the phone, then observe.
  - `device_locked`: the phone is locked or its lock state is unknown; ask the person, or hand it over with `phone.waitAuth(reason)`.
  - `tainted_session`: session tainted by an earlier unverifiable action; call `await phone.observe()` to clear taint before acting. `phone.releaseHid()` works meanwhile but keeps the taint. If observing keeps failing, restart a simulator or emulator with `device.close({ shutdown: true })` and `device.open`, or ask the person to unlock or reconnect a physical phone.
  - `stale_reference`, `stale_observation`, `stale_node`, `target_node_not_found`, `ambiguous_after_ax_reconnect`: the screen, snapshot or element changed; observe and act on the fresh `@eN` refs right away. Inside a halted batch the refusal can say `stale_snapshot`.
  - `foreground_changed`, `app_switched`: another app came to the front since the last observation (`app_switched` stops a batch); observe before acting.
  - `foreground_app_unknown`, `app_unresponsive`: the foreground app could not be identified, or is too slow to answer. Report an app hang, or leave the app with `await phone.press("home")`: a single Home press still goes ahead on an unlocked phone whose last observation showed no excluded app.
  - `target_covered`, `occluded_by_higher_window`, `target_obscured_by_ime`, `target_not_visible`, `target_disabled`: the element is covered (by the keyboard for `target_obscured_by_ime`: Done key or Android `phone.press("back")`), off screen or disabled; clear the way or scroll, then observe.
  - `ambiguous_selector`, `no_focused_field`: several elements match, or no text field has focus; pick one of the returned `candidates`.
  - `screen_not_readable`, `screen_context_mismatch`, `window_not_ready`, `window_offscreen_transition`: the screen was changing or could not be read completely; wait briefly and observe.
  - `surface_metadata_invalid`: the driver could not check the whole screen, so GOAT shows none of it. GOAT already read again where that was safe. The message and `detail` name the cause: `system_layer_unread` (a system dialog such as `Open in "App"?` may be open or just closed: iOS does not always let the driver read it, so look with `device.screenshot` and ask the person to answer it), `accessibility_tree_timeout`, `accessibility_tree_truncated`, `foreground_bundle_missing`, `foreground_bundle_mismatch`, `window_transition`, `lock_state_unknown`, `surface_field_malformed`, `surface_attestation_conflict`, `security_finding_reported` or `attestation_missing`.
  - `not_editable`: the `phone.type` target takes no text (a chat bubble, label, image or button); nothing was sent. If a tap turns it into a field, tap it, observe, then type into the new field.
  - `field_not_ready`: GOAT tapped the field, but could not find it clear of the keyboard; no text was typed. Observe, then type into the field's new ref.
  - `text_not_confirmed`: part of a long text was typed, but the field does not show it as typed, so GOAT stopped. The app may shorten, format or correct text, or the field lost the focus. Observe and compare. `phone.type` replaces what the field holds.
  - `paste_permission_prompt_detected`: the phone asks whether to allow a paste; the person answers it.
- **Arguments and scrolling**:
  - `invalid_argument`: malformed phone argument or arg-order error (remember `phone.type(target, text)` is target-first!), including a number out of range and `holdMs` on a ref.
  - `coord_space_uncalibrated`: `coordSpace: "screenshot"` needs a screenshot first; call `phone.observe({ screenshot: true })`.
  - `unsupported_key_chord`: `phone.pressKey(...)` modifier chord (e.g. `"cmd+a"`) requires a sidecar advertising `keyChords` (`v0.1.0-alpha.19+`).
  - `blocked_url_scheme`, `invalid_url`, `url_handler_blocked`: `phone.openUrl` takes a valid `https://` or `http://` link, or a link of a GOAT app (`goat2://` and its variants), whose handler is known and not protected. A GOAT link is refused while another app registers the same scheme.
  - `clipboard_scope_denied`, `clipboard_unsupported`: the host keeps the phone's clipboard closed by default, or the driver has none; use `phone.type(target, text)`.
  - `scroll_ref_unsupported`: this driver cannot follow a ref while scrolling; pass `targetText`.
  - `scroll_keyboard_occludes_surface`: the keyboard covers the list; dismiss it, then scroll.
  - `scroll_not_found`, `scroll_max_swipes_reached`, `scroll_at_edge`: the target did not show. This host returns them as the `reason` of a normal `{ found: false }` result; as an error they come from an older GOAT host, so treat them as a miss.
  - `ambiguous_app`, `app_not_found`: the name given to `phone.openApp` fits several installed apps, or none exactly; nothing was launched. Pass the `bundleId` of one of the returned `candidates`, or call `phone.listApps({ query })`.
  - `app_list_unavailable`: the phone's driver could not list the installed apps; pass the exact bundle or package ID.
  - `assertion_failed`: a `phone.assert` condition does not hold; `detail` names it. Nothing was sent, so observe and decide.
  - `phone_tool_unsupported`: this phone cannot do that call; section 1 of `references/phone.md` says which phones can.
  - `log_unavailable`, `log_app_unsupported`: the phone gave no log, or the app shares its identity with the system.
  - `recording_active`, `recording_not_found`: stop the running recording first, or start one in this thread.
  - `recording_failed`, `recording_unverified`: nothing was kept; the second means the phone could not say what it showed meanwhile.
  - `setting_unavailable`, `setting_not_applied`, `setting_state_unknown`, `screen_reader_not_installed`: the phone kept or hides the setting; ask the person.
  - `file_not_found`, `file_rejected`, `file_too_large`, `file_save_failed`, `phone_files_unavailable`, `companion_app_outdated`: list again, resend once, or ask the person to open or update GOAT Bridge.
  - `file_path_refused`: only regular files of the workspace go to a phone, never credentials.
  - `file_outcome_unknown`: the file may be in `Download/GOAT`; ask before sending it again.
  - `file_remove_unknown`: list the files again to see whether it is gone. `recording_state_unknown`: call `phone.record({ action: "stop" })` before a new one. After these and `setting_state_unknown` the cell has ended.
  - `screenshotUnavailable` in a GOAT Bridge observation is no refusal, the elements are there: `screen_covered` (the person made the display black, and Android 13 gives no picture then), `screenshot_unsupported` (Android 10), `screenshot_failed` (observe again).
  - `launch_rejected`: the app could not be launched; check that the bundle or package ID is installed.
- **Secrets and people**:
  - `wait_auth_required`: a policy guard wants a person to do this step; ask them, then observe.
  - `wait_auth_pending`: human authentication handoff is pending (Face ID / Touch ID / passcode); wait for the human to finish.
  - `wait_auth_timeout`, `wait_auth_unverified`, `wait_auth_expired`: `phone.waitAuth()` ended without seeing the person authenticate (still locked, never locked, or the handoff ended); no input was sent (`effectStarted: true`: GOAT had released its input session) and the handoff is closed. Ask the person again.
  - `incoming_call_active`: incoming or active call overlay detected; wait until the call ends.
  - `no_secure_target_detected`: no secure field or keypad detected for `phone.fillSecret(...)`; observe a secure target first.
  - `secure_target_required`, `target_not_secure_field`, `keypad_target_required`: `phone.fillSecret(handle, mode, target)` needs the secure field (text) or the keypad (keypad) as its target; the session is not tainted. Observe and pass `obs.ref(n)` of the right element.
  - `secure_field_requires_fill_secret`, `secure_element_blocked`: a password field takes only `phone.fillSecret(...)`, no gesture may cross it, and `phone.assert` says nothing about the text of its screen.
  - `secret_handle_required`, `credential_unavailable`, `secret_scope_mismatch`, `secret_destination_refused`, `secret_fill_unsupported`: the secret is missing, used up, meant for something else, not allowed in this app, or not supported by the driver; ask the person with `goat_handoff_create`.
  - `secret_settlement_failed`: the fill may have landed, but the host could not close the secret (`effectStarted: true`, `taint_abort`); observe.
- **Driver, device and time**:
  - `input_injector_busy`, `device_busy`, `uiautomation_busy`, `driver_not_sent`, `input_gesture_cancelled`: the driver did not dispatch input (receipts may attach `driverDiagnostics` with queue/backend details). Wait briefly, call `await phone.observe()`, and retry.
  - `input_injector_unavailable`, `hid_unavailable`, `background_hid_unavailable`: input injection is unavailable (check `driverDiagnostics`, OEM Developer Options / DEX / pairing readiness, or restart the simulator, and ask the person).
  - `partial_touch_injection_refused`: a touch failed after contact, so it may have landed (`taint_abort`); observe before acting.
  - `ax_timeout`, `accessibility_unavailable`, `uiautomation_connect_failed`: the accessibility service timed out or is unavailable; wait briefly and re-observe, or leave a hung app with `phone.press("home")`.
  - `screen_capture_unavailable`, `screenshot_consent`, `dex_not_bundled`, `developer_mode_disabled`: the phone cannot be captured or driven until the person allows it, turns on Developer Mode, or repairs the phone sidecar.
  - `device_not_found`: device disconnected or missing; check `device.list` and rebind `screen.phone()`. Binding a phone that was unplugged releases this thread's control of it; call `device.close({ deviceId, shutdown: false })` to drop it from the open devices. An Android phone GOAT knows gets up to 3 s to come back first, so do not add your own retry loop.
  - `device_unauthorized`: the Android phone is attached but has not allowed USB debugging for this computer; ask the person to unlock it and accept the prompt, then bind again.
  - `client_disconnected`, `tunnel_unavailable`, `phone_unavailable`: the connection to the phone or its sidecar is down; check `device.list` and the cable, then rebind.
  - `deadline_exceeded`: too little time was left in the cell to wait or to see an input's outcome (an input needs 10 s on a physical phone and 2 s on a simulator or emulator, plus any `holdMs`), so nothing was sent. Continue in a new cell; a screen cell may ask for up to 120 s with `limits.cellWallMs` (default 30 s).
  - `wait_timeout`, `wait_inconclusive`, `wait_unverified`: a wait ran out of time, or could not read the screen completely; waits send nothing, so observe and wait again.
  - `unknown_outcome`: input may have landed (`effectStarted: true`, `taint_abort`).
  - `call_limit`, `reply_too_large`, `image_too_large`: the call does not fit this cell's budget; split the steps, narrow `maxElements`, or take the screenshot in a new cell.
  - `invalid_image`, `invalid_binding`: the engine returned a reply the host does not accept; bind and observe again, and report it when it repeats.
- **Another machine's phone (`screen.phone({ host })`)**:
  - `live_access_off`, `live_access_view_only`, `live_access_revoked`, `remote_physical_phone_refused`, `remote_phone_refused`, `skill_disabled`: that machine does not allow this; its person decides in Remote access.
  - `remote_phone_unsupported`, `secret_fill_remote_refused`, `remote_phone_unknown_arg`, `remote_phone_args_too_large`, `remote_phone_bad_device`, `remote_phone_bad_limits`: this call or argument does not run across machines (gestures, `phone.openUrl`, `phone.waitAuth`, secrets, `holdMs`, `coordSpace`).
  - `control_not_held`: call `await phone.claimControl()` on that phone first.
  - `remote_phone_unavailable`, `remote_outdated`, `peer_unreachable`, `brain_fenced`: that machine cannot be reached, is too old, or this bot may not write to it now.
  - `remote_phone_failed`: no answer came back; after input it may have landed (`taint_abort`), so observe.

## Receipt categories

- `confirmed`: proves an effect (or a complete read).
- `unverifiable`: input was sent without proof of its effect (common for desktop inputs). **Readback Honesty Rule**: `verdict: "unverifiable"` is NEVER confirmation that text or an action landed — always verify with `observe()`, `waitFor()`, or readback before claiming success, and never resend blindly.
- `suspected_noop`: input was sent, but no effect was seen; later inputs still run, so observe before retrying and never blindly resend.
- `refused`: that call was not sent (`effectStarted: false`, `nothingSent: true`).
- `unknown_outcome`: an input may have landed (for a read, only the result is unknown and `possibleCommit` is `false`).
- `partial`: part of the operation may have landed; observe before sending the same uncertain input again.

## Read evidence

For app reads (`app.observe()`, `app.screenshot()`):
- `read:completed` (`confirmed`): the read returned everything it asked for.
- Otherwise the app read is `unverifiable` and names why:
  - `read:cut`: cut by its tree budget or the driver's walk.
  - `read:filtered`: filtered by the driver, so text under filtered elements was not searched.
  - `read:incomplete_search`: a `query` could not search the whole tree.
  - `read:degraded`: the accessibility read degraded.
  - `read:image_omitted`: the screenshot was not returned.

A read receipt never counts as a possible write (`possibleCommit: false`), and an incomplete read cannot prove that an omitted item is absent. A tab read is `confirmed` even when its tree is truncated, so for tabs inspect the observation's `truncated`, `omitted`, and `warnings` instead of relying on the receipt alone.
