# Screen errors and receipts

For each error follow its `nextStep`. Delivery below concerns the failing call; an earlier call in the same cell may have landed even when this call sent nothing. Check `effectStarted`, `nothingSent`, `safety`, and every receipt before deciding. Never replay input that may have landed; observe first (on an app, a full `observe()` lifts a halted cell; a query or a page does not). Reads (`observe`, `waitFor`, `read`, `fetch`, `status`, `logs`, `list*`, `discover`) change nothing: a cut or failed read keeps `effectStarted: false` and `possibleCommit: false`, and may simply be read again. `tab.evaluate()` returns `evaluation_failed` when a JS exception is thrown inside the page; a refusal before it runs (`params_not_allowed`, or `redaction_refused` on `document.cookie` / `cookieStore` access) sent nothing (`nothingSent: true`).

## 2-Tier Refusal Policy (`RefusedResult` vs `ScreenError`)

- **OS & guard stops (ask person; throws `ScreenError`)**:
  - OS permissions & prompts: `accessibility_denied`, `screen_recording_denied`, `automation_denied`, `permission_denied`, Windows UAC/UIPI/Session 0 secure desktop, Linux Wayland desktop portal consent.
  - Human control & privacy surfaces: `user_in_control`, `user_intervened`, `stopped`, `stopped_by_person` / `input_cancelled` (physical `Esc`), `screen_locked`, `app_excluded` (including driver-enforced hard denylist `computer_denylist_refused`, Tier 1 HardBlock refusing capture, accessibility, and input on password managers, keychains, and OS security/privacy surfaces before dispatch), `private` (passwords, OTP, payment, passkey).
  - Confirmation & plan guards: `confirm_required`, `plan_mode_denied`, and explicit confirmation/plan-mode guards.
- **Tier 2 Operational & unknown/unmapped driver refusals (DO NOT STOP; pass-through `RefusedResult`)**:
  - Codes such as `driver_refused`, `not_editable`, `window_not_key`, `input_busy`, `control_unsupported`, `background_unavailable`, `stale_basis`, `inter_field_fresh_view_blocked` (re-observe before typing into the next field), `linux_hyprland_plugin_abi` / `linux-hyprland-plugin-abi` (Hyprland `>= 0.57` plugin ABI mismatch: report that the Hyprland plugin needs rebuilding while continuing via AT-SPI or `app.bringToFront()` when permitted), or **any unfamiliar/unmapped driver refusal code** return `{ ok: false, verdict: "refused", recoverable: true, effectStarted, nothingSent, code, refusalCode, recoveryAction, reason, nextStep, nextCall?, playbook?, retryAfterMs?, warnings?, result? }` non-throwing by default (pass `{ throwOnRefusal: true }` to opt in to throwing `ScreenError`).
  - Do NOT stop or escalate to the human: inspect `res.nextStep`, `res.nextCall`, and `references/playbooks/<res.playbook>.md` (when `res.playbook` is set), re-observe, and adapt with fallback strategies (click-then-type, `setValue`, `app.menu(...)` / shortcut, `app.press(..., { delivery_mode: "foreground" })` for keys only, or `await app.bringToFront()` -> act -> `await app.endForeground()` — under an active `bringToFront()` lease, GOAT automatically escalates pre-dispatch `background_unavailable` inputs once per call to foreground delivery until `endForeground()`, never with `send: true`; never pass `click(t, { foreground: true })`). On Windows, modern non-HMENU apps (WinUI 3 / UWP / WPF / Ribbon / Chromium) can refuse `app.menu(...)` with `background_unavailable`; recover via UIA menu controls from `app.observe()`, keyboard shortcuts, or `await app.bringToFront()` -> act -> `await app.endForeground()`.

## Error codes (`ScreenRunErrorCode`)

- `invalid_argument`: invalid call, target shape, or options (for example an unknown option key, invalid modifier, or out-of-range `holdMs`/`amount`); nothing sent for preflight refusals; fix the argument and observe again.
- `unsupported`: the target cannot perform the requested operation (for example, tabs refuse `holdMs` and `delivery_mode`, apps refuse tab-only helpers, an app `hover` the app did not see answers a `RefusedResult` with `refusalCode: "hover_not_delivered"` (only GOAT's cursor moved, nothing was sent to the app; act on the hover-only control's element ref instead), file inputs require `tab.upload()`, `<select>` controls require `tab.select()`, and occluded browser targets require dismissing or scrolling past the blocking layer first; preflight refusals send nothing); otherwise check `effectStarted` and the receipt and use a supported screen action after observing.
- `unavailable`: surface or target is unavailable; check `effectStarted` and the receipt; if desktop input is busy or its lease cannot be checked, wait a moment and observe again before acting; otherwise observe again when available or ask the person.
- `target_missing`: target, element, or window not found; check `effectStarted` and the receipt (a launch may have started); follow `nextStep`: for an app, call `screen.discover()` and rebind with `screen.app({ bundle_id, window_id })`; for a tab element, observe and use its current number, wait for it with `tab.waitFor({ target })`, or narrow the selector.
- `target_ambiguous`: more than one target, process, window, or element matches; check `effectStarted` and the receipt; follow `nextStep`: for an app, call `screen.discover()` and rebind with `screen.app({ bundle_id, window_id })`; for a tab element, use its number from `tab.observe()` or a narrower selector.
- `stale_reference`: observation, handle (`obs.ref(n)`), screenshot point, or target reference expired (or a handle was copied instead of passed directly as the target argument, or `inter_field_fresh_view_blocked` fired because a fresh `await app.observe()` is required before typing into the next field); usually nothing sent, though a launch that already went out keeps this code; check `effectStarted` and the receipt, then observe again; for an app target its `nextStep` names why (an earlier turn, another run, a control change, lost permission, a replaced window) and the exact `screen.app({ bundle_id, window_id })` call; rebind a stale tab with `screen.tab(...)` and observe; when the person took control, wait until they hand it back.
- `blocked_url`: the person blocked this browser host for agents; a tab opened before a redirect reached the blocked host carries `effectStarted: true`; do not try another route to it, tell the person.
- `browser_surface_required`: `screen.app()` input aimed at a browser's web page or address bar, or at an element GOAT could not place (`detail` is `web_content`, `address_bar`, or `unverified_target`); nothing sent; use `screen.tab()` or `screen.openTab({ url })` for web pages; for a browser's own native dialog or sheet, observe it again and act on its current rows.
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
- `not_run`: an earlier call failed and this call was not dispatched; nothing sent for this call; inspect the first failure and observe again in a new cell.

A cell error may say `First failure: call N ... (nothing sent)` or `(may have landed)`. This identifies the first failed call, not proof that other calls did nothing. Read the journal and observe before replaying earlier input that may have landed.

## Browser tab refusal codes

GOAT's browser can refuse a tab request with its own reason; the error's `code` is that reason and the call sent nothing (`effectStarted: false`). These codes are outside the `ScreenRunErrorCode` list above.

- `stale_generation`: the page your element numbers came from was replaced (navigation, reload, or a redaction reset). Rebinding with `screen.tab(...)` alone does not clear it: call `await tab.observe()` and act on the new numbers.
- `evaluation_failed`: a JavaScript exception was thrown inside `tab.evaluate(expression)` (NOT `unknown_outcome`). For a read-only expression nothing changed on the page; fix the expression (or wrap it in `try` / `catch`) and evaluate again.
- `redaction_refused`: sensitive page content, a filled secret, or a blocked `tab.evaluate()` expression accessing `document.cookie` or `cookieStore` was refused pre-execution (`nothingSent: true`, `effectStarted: false`). Do not repeat the same read or evaluation; check `await tab.status()`, observe a narrower non-sensitive `scope`, or ask the person to handle the page.
- `field_mismatch`: the target no longer resolves to a usable element (a selector or `role=` selector matched nothing, the observed element is gone, `tab.select` aimed at something that is not a select control, or a secret fill found no matching field). Observe again and use a current number or a narrower selector.
- `params_not_allowed`: the browser rejected the call's arguments, for example a wrong argument shape or order, text over the size limit, or a `tab.select` value or label that matches no option. Check the method signature (`tab.type(text, target)`, `tab.select(target, value | string[] | { value?, label?, values? })`), observe the control's options, and send corrected arguments.
- `restricted_url`: the address is not in plain form (a `user:password@` part, a percent-encoded or dot-edged host, an IPv4 address that is not four decimal numbers, an IPv6 zone id, a host IDNA rejects, or a scheme other than http(s) and `about:blank`), or it is a browser extension store or password-manager vault; a tab on one of those takes only `close()` or `goto()` elsewhere. Pass the plain address; never retry another spelling of a refused site.
- `auth_wall` (`needsHuman: true`): the tab is on an identity-provider sign-in or consent page, an OAuth or SAML request, or a CAPTCHA or bot challenge. Every call that could act on the page (click, type, press, setValue, select, drag, upload, evaluate, waitForFunction, dialog, route, clearStorage) is refused there; observing, reading, waiting and navigating are not. Ask the person to finish the step in the tab, then `observe()` again. Never type credentials into it or try to get around it.
- `read_only_origin` (`needsHuman: true`): the tab is on a payment or checkout page, which agents only read. Ask the person to complete the payment step.
- After a navigation, click or key press, the next call that could act on the page first reads the tab's status, so these refusals follow the page the tab is on now.

If an element-resolution failure happens after the input already started, the browser reports `unknown_outcome` instead; observe before sending again.

## Phone refusal codes & uncatchable `taint_abort` (`screen.phone()`)

- **Uncatchable `taint_abort`**: when a `screen.phone()` mutation returns `Unverifiable` or `Effect::Unknown` (`unknown_action_effect` / `unknown_outcome`), the host immediately aborts the cell with `abortReason: "taint_abort"` (`poisoned: true`), piercing guest `try / catch`. Subsequent mutations fail with `tainted_session` until a fresh `await phone.observe()` clears taint.
- **Engine refusal codes (`nothingSent: true`)**:
  - `privacy_curtain_active`: privacy curtain is active. The message names why: GOAT's emergency stop, a protected step such as a secret fill, the phone paused in GOAT (the person resumes it in Devices), or the phone itself reporting a person or a protected step. `await phone.observe()` reports the same curtain as `privacyCurtainActive` (with `privacyCurtainTrigger` when GOAT raised it); continue once it is `false`.
  - `secure_screen_detected` / `secure_screen_active`: an active secure screen (`FLAG_SECURE` or system secure surface) blocked observation or input (`nothingSent: true`); wait until the person finishes the secure step.
  - `input_injector_busy` / `driver_not_sent`: the driver did not dispatch input (`nothingSent: true`; receipts may attach `driverDiagnostics` with queue/backend details). Wait briefly, call `await phone.observe()`, and retry.
  - `input_injector_unavailable`: phone/Android input injection is unavailable (`nothingSent: true`; check `driverDiagnostics`, OEM Developer Options / DEX / pairing readiness, and ask the person).
  - `operator_only`: only the human operator may stop, resume, or manage this control lease (`nothingSent: true`).
  - `ax_timeout`: accessibility query timed out (`nothingSent: true` on observe — retryable; wait briefly and re-observe, or leave a hung app with `phone.press("home")`).
  - `app_unresponsive`: the foreground app did not answer accessibility queries in time (it may be hung), so input was not sent. Report an app hang, or leave the app with `await phone.press("home")`: a single Home press still goes ahead on an unlocked phone whose last observation showed no excluded app.
  - `stale_observation`: the screen changed since the last observation, so the phone refused the input. Observe and act on the fresh snapshot right away; on a screen that keeps updating, target an element that stays put.
  - `target_obscured_by_ime`: the target element is obscured by the on-screen keyboard (`nothingSent: true`). Dismiss the IME (Done key or Android `phone.press("back")`) or scroll, then re-observe.
  - `unsupported_key_chord`: `phone.pressKey(...)` modifier chord (e.g. `"cmd+a"`) requires a sidecar advertising `keyChords` (`v0.1.0-alpha.19+`, `nothingSent: true`).
  - `deadline_exceeded`: too little time was left in the cell to wait or to see an input's outcome (a physical phone needs about 10 s per input), so nothing was sent. Continue in a new cell; a screen cell may ask for up to 120 s with `limits.cellWallMs` (default 30 s).
  - `stale_control_epoch`: control lease epoch expired or was preempted; re-claim via `await phone.claimControl()` (0 args).
  - `control_locked` (also `missing_control_epoch`): phone is read-only; call `await phone.claimControl()` (0 args) before mutating.
  - `control_paused` (also `device_paused`): paused after human takeover or emergency stop; wait for resume and re-claim control.
  - `emergency_stopped`: emergency stop active; wait for resume and re-claim control.
  - `tainted_session`: session tainted by an earlier unverifiable action; call `await phone.observe()` to clear taint before acting.
  - `stale_reference` (`stale_snapshot`, `no_active_snapshot`, `element_not_found`): call `await phone.observe()` for fresh `@eN` refs.
  - `wait_auth_pending`: human authentication handoff is pending (Face ID / Touch ID / passcode); wait for the human to finish.
  - `wait_auth_timeout` / `wait_auth_unverified` / `wait_auth_expired`: `phone.waitAuth()` ended without seeing the person authenticate (still locked, never locked, or the handoff ended); no input was sent (`effectStarted: true`: GOAT had released its input session) and the handoff is closed. Ask the person again.
  - `incoming_call_active` / `active_call_in_progress`: incoming or active call overlay detected (`nothingSent: true`); wait until the call ends.
  - `no_secure_target_detected`: no secure field or keypad detected for `phone.fillSecret(...)`; observe a secure target first.
  - `secure_target_required` / `target_not_secure_field` / `keypad_target_required`: `phone.fillSecret(handle, mode, target)` needs the secure field (text) or the keypad (keypad) as its target; nothing was sent and the session is not tainted. Observe and pass `obs.ref(n)` of the right element.
  - `device_not_found`: device disconnected or missing; check `device.list` and rebind `screen.phone()`. Binding a phone that was unplugged releases this thread's control of it; call `device.close({ deviceId, shutdown: false })` to drop it from the open devices.
  - `invalid_argument`: malformed phone argument or arg-order error (remember `phone.type(target, text)` is target-first!).
  - `policy_denied` (fallback `phone_refused`): denied by device policy guard (plus host-policy `computer_use_emergency_stopped`, `device_support_disabled`, `device_agent_access_disabled`, `device_control_unapproved`, `control_disabled`, `phone_access_policy_unconfigured`).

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
