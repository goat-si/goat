//! Static refusal catalog and adapter/discovery error mapping for [`Goat2PhoneEngine`].

use super::*;

/// A curtain the device itself reported (not the host gate, see `phone_engine_curtain.rs`).
const PRIVACY_CURTAIN_NEXT_STEP: &str = "Call phone.observe() until privacyCurtainActive is false, then retry. If a person is using the phone or a secure step is on screen, wait for them to finish.";

pub(super) fn static_refusal_info(raw_code: &str) -> (&'static str, &'static str, &'static str) {
    match raw_code {
        "credential_unavailable" | "secret_not_found" | "secret_unavailable" => (
            "credential_unavailable",
            "The secret ref is unknown, expired, already used, from another project, or its store is unavailable; nothing was sent.",
            "Ask the person for the credential again with goat_handoff_create.",
        ),
        "secret_scope_mismatch" => (
            "secret_scope_mismatch",
            "This secret ref is bound to a website sign-in, login or card and cannot be typed on a phone; nothing was sent.",
            "Ask the person for a credential meant for this app with goat_handoff_create.",
        ),
        "device_locked" | "device_lock_state_unknown" => (
            "device_locked",
            "The phone is locked or its lock state is unknown; host secrets are typed only on an unlocked phone. Nothing was sent.",
            "Ask the person to unlock the phone, then call phone.observe() and retry.",
        ),
        "ddi_not_mounted" => (
            "ddi_not_mounted",
            "The iPhone's Developer Disk Image is not mounted, so its screen cannot be read or driven; nothing was sent.",
            goat2_phone::recovery_next_step("ddi_not_mounted")
                .unwrap_or("Ask the person to prepare the phone in Xcode, then call phone.observe()."),
        ),
        "ambiguous_app" => (
            "ambiguous_app",
            "Several installed apps match that name; nothing was sent.",
            "Pass the bundleId of one of the returned candidates, or list them with phone.listApps({ query }).",
        ),
        "app_not_found" => (
            "app_not_found",
            "No installed app has that name or bundle ID; nothing was sent.",
            "Pass the bundleId of a returned candidate, or find the app with phone.listApps({ query }).",
        ),
        "app_list_unavailable" => (
            "app_list_unavailable",
            "This phone's driver could not list the installed apps; nothing was sent.",
            "Pass the exact bundle or package ID to phone.openApp().",
        ),
        "phone_tool_unsupported" => (
            "phone_tool_unsupported",
            "This phone cannot do that from here; nothing was sent.",
            "phone.syslog and phone.record work on Android over adb and on iOS Simulators, phone.dnd on Android over adb, phone.voiceover on both, and phone.files on a phone with the GOAT Bridge app.",
        ),
        "log_unavailable" => (
            "log_unavailable",
            "The phone did not hand out its log; nothing was sent.",
            "Check that the phone is connected, then try once more.",
        ),
        "log_app_unsupported" => (
            "log_app_unsupported",
            "This app shares its identity with the system, so its log cannot be told apart from others; nothing was sent.",
            "Read the log of another app, or use what phone.observe() shows.",
        ),
        "recording_active" => (
            "recording_active",
            "This phone is being recorded already; nothing was sent.",
            "Call phone.record({ action: \"stop\" }) first.",
        ),
        "recording_not_found" => (
            "recording_not_found",
            "No recording of this thread runs on this phone.",
            "Start one with phone.record({ action: \"start\" }).",
        ),
        "recording_failed" => (
            "recording_failed",
            "The phone did not deliver a recording, and nothing of it was kept.",
            "Call phone.observe() to check the phone, then start again.",
        ),
        "recording_unverified" => (
            "recording_unverified",
            "The recording was deleted, because the phone could not say what was on the screen meanwhile.",
            "Observe the phone, then record a shorter time.",
        ),
        "recording_state_unknown" => (
            "recording_state_unknown",
            "The phone did not say in time whether the recording runs.",
            "Call phone.record({ action: \"stop\" }) before starting another one.",
        ),
        "setting_unavailable" => (
            "setting_unavailable",
            "The phone did not say how this setting stands; nothing was changed.",
            "Ask the person to change it on the phone.",
        ),
        "setting_not_applied" => (
            "setting_not_applied",
            "The phone kept the setting as it was.",
            "Ask the person to change it on the phone.",
        ),
        "setting_state_unknown" => (
            "setting_state_unknown",
            "The phone does not say whether the setting changed.",
            "Read the setting again before changing it.",
        ),
        "screen_reader_not_installed" => (
            "screen_reader_not_installed",
            "This phone has no known screen reader; nothing was changed.",
            "Ask the person to install one.",
        ),
        "file_not_found" => (
            "file_not_found",
            "That file is not there any more.",
            "Call phone.files({ action: \"list\" }) for the current files.",
        ),
        "file_rejected" => (
            "file_rejected",
            "The file did not arrive the way it was sent, so nothing was kept.",
            "Send or fetch it once more.",
        ),
        "file_too_large" => (
            "file_too_large",
            "Files to and from a phone can be 16 MB at most; nothing was sent.",
            "Use a smaller file.",
        ),
        "file_path_refused" => (
            "file_path_refused",
            "This file may not leave this machine; nothing was sent.",
            "Use an absolute path of a regular file inside the workspace. Credential files are never sent.",
        ),
        "file_save_failed" => (
            "file_save_failed",
            "This machine could not save the file.",
            "Check the free space, then try again.",
        ),
        "file_outcome_unknown" => (
            "file_outcome_unknown",
            "The phone did not confirm that it saved the file. It may be there.",
            "Ask the person to look in Download/GOAT before sending it again.",
        ),
        "file_remove_unknown" => (
            "file_remove_unknown",
            "The phone did not confirm that it deleted the file.",
            "List the files again to see whether it is still there.",
        ),
        "phone_files_unavailable" => (
            "phone_files_unavailable",
            "The phone did not take part in the file exchange; nothing was kept.",
            "Check that GOAT Bridge is connected, then try again.",
        ),
        "companion_app_outdated" => (
            "companion_app_outdated",
            "The GOAT Bridge app on the phone is older than this call; nothing was sent.",
            "Ask the person to update GOAT Bridge.",
        ),
        "secret_destination_refused" => (
            "secret_destination_refused",
            "The foreground app is a web browser or unknown; host secrets are typed only into a known app. Nothing was sent.",
            "Use tab.fillSecret for websites, or ask the person to enter it on the phone.",
        ),
        "secret_fill_unsupported" => (
            "secret_fill_unsupported",
            "This phone's driver cannot take a host secret yet; nothing was sent.",
            "Ask the person to enter the credential on the phone with goat_handoff_create.",
        ),
        "privacy_curtain_active" => (
            "privacy_curtain_active",
            "The phone reported its privacy curtain (a person using it, or a protected step on screen); phone action was refused before sending.",
            PRIVACY_CURTAIN_NEXT_STEP,
        ),
        "stale_observation" => (
            "stale_observation",
            "The screen changed since the last observation, so the phone refused the input; nothing was sent.",
            "Call phone.observe() and act on the fresh snapshot right away, in the same cell. On a screen that keeps updating, target an element that stays put (tab bar, header) by its fresh ref.",
        ),
        "stale_control_epoch" => (
            "stale_control_epoch",
            "Phone control epoch is stale; another controller or pause preempted this lease.",
            "Re-claim phone control before acting again.",
        ),
        "control_locked" | "missing_control_epoch" => (
            "control_locked",
            "Phone is read-only; claim control before mutating.",
            "Call phone.claimControl() before mutating.",
        ),
        "control_lock_denied" => (
            "control_lock_denied",
            "Phone control lock is currently held by another owner or unavailable; nothing was sent.",
            goat2_phone::recovery_next_step("control_lock_denied").unwrap_or(
                "Call device.open for this device first, wait for the current holder or call phone.releaseControl() from the owning thread, then retry phone.claimControl().",
            ),
        ),
        "control_paused" | "device_paused" => (
            "control_paused",
            "Phone is paused (operator pause, human takeover, or emergency stop); nothing was sent.",
            "Ask the person to click Resume in the Devices panel (or resume from emergency stop), then call phone.observe() and phone.claimControl().",
        ),
        "emergency_stopped" => (
            "emergency_stopped",
            "Phone emergency stop is active.",
            "Resume from emergency stop and re-claim control.",
        ),
        "tainted_session" => (
            "tainted_session",
            "Phone session is tainted after an unverifiable action.",
            goat2_phone::recovery_next_step("tainted_session")
                .unwrap_or("Call phone.observe() before acting."),
        ),
        "not_editable" => (
            "not_editable",
            "The target element takes no text; nothing was sent.",
            goat2_phone::recovery_next_step("not_editable")
                .unwrap_or("Type into a text field from phone.observe()."),
        ),
        "stale_snapshot" | "no_active_snapshot" | "element_not_found" | "stale_reference" => (
            "stale_reference",
            "Phone element or snapshot reference is stale.",
            "Call phone.observe() to refresh element references.",
        ),
        "wait_auth_required" => (
            "wait_auth_required",
            "The phone's policy asks for a person before this action; nothing was sent.",
            "Ask the person to do this step on the phone, then call phone.observe(). While the phone is locked, hand it over with phone.waitAuth(reason).",
        ),
        "wait_auth_pending" => (
            "wait_auth_pending",
            "Human authentication handoff is pending on this phone.",
            "Complete human authentication before acting.",
        ),
        "wait_auth_timeout" => (
            "wait_auth_timeout",
            "The person did not finish unlocking or authenticating on the phone in time. GOAT sent no input and has closed the handoff.",
            "Ask the person to unlock the phone, then call phone.waitAuth() again or phone.observe().",
        ),
        "wait_auth_unverified" => (
            "wait_auth_unverified",
            "The phone never showed a lock screen or secure prompt, so GOAT could not watch a person authenticate. GOAT sent no input and has closed the handoff.",
            "Call phone.observe(); use phone.waitAuth() only while the phone is locked or shows a passcode or password prompt.",
        ),
        "wait_auth_expired"
        | "wait_auth_not_pending"
        | "wait_auth_invalid_token"
        | "wait_auth_token_reused"
        | "wait_auth_intent_mismatch" => (
            "wait_auth_expired",
            "The authentication handoff ended before GOAT could resume it. GOAT sent no input.",
            "Call phone.observe() to check the phone, then call phone.waitAuth() again if it is still locked.",
        ),
        "incoming_call_active" | "active_call_in_progress" => (
            "incoming_call_active",
            "Incoming or active phone call detected; phone action refused.",
            "Wait until the call ends, then call phone.observe().",
        ),
        "no_secure_target_detected" => (
            "no_secure_target_detected",
            "No secure field or keypad detected for secret fill; nothing was sent.",
            "Call phone.observe() on the screen with the secure field or keypad, then phone.fillSecret(handle, mode, obs.ref(n)).",
        ),
        "secure_target_required" => (
            "secure_target_required",
            "A text secret fill on an unlocked screen needs the secure field as its target; nothing was sent.",
            "Call phone.observe(), then phone.fillSecret(handle, 'text', obs.ref(n)) with the password field's ref.",
        ),
        "target_not_secure_field" => (
            "target_not_secure_field",
            "The target of this secret fill is not a secure (password) field; nothing was sent.",
            "Call phone.observe() and pass the secure field's ref: phone.fillSecret(handle, mode, obs.ref(n)).",
        ),
        "keypad_target_required" => (
            "keypad_target_required",
            "A keypad secret fill needs the passcode keypad on screen as its target; nothing was sent.",
            "Call phone.observe() on the keypad screen, then phone.fillSecret(handle, 'keypad', obs.ref(n)) or use 'text' with the secure field.",
        ),
        "phone_unavailable" => (
            "phone_unavailable",
            "Phone automation sidecar is not provisioned or unavailable on this host.",
            "Install or bundle the agent-iphone sidecar (or enable GOAT2_PHONE_AUTO_INSTALL=1) and retry screen.phone().",
        ),
        "adb_unavailable" => (
            "phone_unavailable",
            "The Android ADB server could not be reached by the phone automation sidecar; nothing was sent.",
            "Start the ADB server (`adb start-server`), verify `adb devices` and `ANDROID_ADB_SERVER_PORT`, then retry screen.phone().",
        ),
        "sidecar_abi_unsupported" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) cannot start on this host: this OS's system libraries are older than the sidecar build requires (detail names the missing version). Nothing was sent to the phone.",
            "Retrying will fail the same way. Update GOAT to a build whose agent-iphone sidecar supports this OS, or use a phone attached to another machine with screen.phone({ host }).",
        ),
        "sidecar_launch_failed" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) failed to start on this host (detail names the failure). Nothing was sent to the phone.",
            "Reinstall or update GOAT so the agent-iphone sidecar is replaced, then retry screen.phone().",
        ),
        "sidecar_provision_failed" => (
            "phone_unavailable",
            "The phone automation sidecar (agent-iphone) could not be downloaded, verified or installed on this host (detail names the step). Nothing was sent to the phone.",
            "Check network access to github.com and free disk space, then retry screen.phone().",
        ),
        "device_not_found" => (
            "device_not_found",
            "Phone device was not found.",
            "Verify the device is connected and re-bind.",
        ),
        "device_unauthorized" => (
            "device_unauthorized",
            "The phone is connected, but it has not allowed USB debugging for this computer; nothing was sent.",
            "Ask the person to unlock the phone and accept the \"Allow USB debugging\" prompt (or pair Wireless debugging again), then retry screen.phone().",
        ),
        "invalid_argument" => (
            "invalid_argument",
            "Invalid phone command argument.",
            "Check argument types and ranges.",
        ),
        "launch_rejected" => (
            "launch_rejected",
            "The requested application could not be launched on this phone; nothing was sent.",
            "Verify the app bundle or package identifier is installed and launchable, then retry.",
        ),
        "hard_denied_app" | "blocked_bundle" => (
            "hard_denied_app",
            "Phone Use cannot open, observe or control this sensitive app.",
            "Stop and let the person handle this app. Resume with phone.observe() only after they switch to an allowed app.",
        ),
        "blocked_url_scheme" => (
            "blocked_url_scheme",
            "This URL scheme is blocked by Phone Use security policy; nothing was sent.",
            goat2_phone::recovery_next_step("blocked_url_scheme")
                .unwrap_or("Use an allowed https:// or http:// URL."),
        ),
        "invalid_url" => (
            "invalid_url",
            "The requested URL is invalid or contains disallowed characters; nothing was sent.",
            goat2_phone::recovery_next_step("invalid_url")
                .unwrap_or("Provide a valid https:// or http:// URL."),
        ),
        "url_handler_blocked" => (
            "url_handler_blocked",
            "The URL handler resolves to a protected app or could not be verified; nothing was sent.",
            goat2_phone::recovery_next_step("url_handler_blocked")
                .unwrap_or("Ask the person to open this URL on the phone."),
        ),
        "clipboard_scope_denied" => (
            "clipboard_scope_denied",
            "This host keeps the phone's clipboard closed to agents (the default); nothing was sent.",
            "Enter text with phone.type(target, text) and read text from phone.observe().",
        ),
        "clipboard_unsupported" => (
            "clipboard_unsupported",
            "This phone driver does not support clipboard operations; nothing was sent.",
            "Enter text with phone.type(target, text) and read text from phone.observe().",
        ),
        "screen_context_mismatch" => (
            "screen_context_mismatch",
            "The screen context changed during capture; pixels were withheld.",
            goat2_phone::recovery_next_step("screen_context_mismatch")
                .unwrap_or("Call phone.observe() again."),
        ),
        "secure_screen_detected" | "secure_screen_active" => (
            "secure_screen_detected",
            "Phone Use cannot interact with this protected screen or element.",
            "Ask the person to complete the protected step on the phone, then call phone.observe() on the next screen.",
        ),
        "secure_element_blocked" => (
            "secure_element_blocked",
            "Target or gesture intersects a secure element (password/passcode field); nothing was sent.",
            goat2_phone::recovery_next_step("secure_element_blocked").unwrap_or(
                "Use phone.fillSecret() for password fields, avoid secure elements in gestures, or ask the person to handle it.",
            ),
        ),
        "secure_field_requires_fill_secret" => (
            "secure_field_requires_fill_secret",
            "A secure field requires phone.fillSecret() instead of phone.type(); nothing was sent.",
            goat2_phone::recovery_next_step("secure_field_requires_fill_secret").unwrap_or(
                "Call phone.observe() and use phone.fillSecret() with the secure field's ref. Never type the secret as text.",
            ),
        ),
        "target_covered" => (
            "target_covered",
            "The target element is covered by another UI element, overlay, sheet, or keyboard; nothing was sent.",
            goat2_phone::recovery_next_step("target_covered").unwrap_or(
                "Call phone.observe() to inspect what covers the target, dismiss the covering overlay or keyboard, or tap visible coordinates directly.",
            ),
        ),
        "target_disabled" => (
            "target_disabled",
            "The target element is disabled and cannot be activated; nothing was sent.",
            goat2_phone::recovery_next_step("target_disabled").unwrap_or(
                "Call phone.observe() to check what prerequisite input or toggle enables this control before retrying.",
            ),
        ),
        "screen_not_readable" => (
            "screen_not_readable",
            "The live screen tree could not be fully read to verify secure elements; nothing was sent.",
            goat2_phone::recovery_next_step("screen_not_readable").unwrap_or(
                "Call phone.observe() to verify the screen is readable and retry.",
            ),
        ),
        "foreground_app_unknown" | "foreground_unknown" => (
            "foreground_app_unknown",
            "The foreground app could not be identified.",
            "Ask the person to bring an allowed app to the foreground, then call phone.observe() to verify it.",
        ),
        "app_unresponsive" => (
            "app_unresponsive",
            "The foreground app is too slow to answer accessibility queries, so it could not be identified; nothing was sent.",
            goat2_phone::recovery_next_step("app_unresponsive").unwrap_or(
                "The app may be hung. Report an app hang, or call phone.press('home') to leave it, then phone.observe().",
            ),
        ),
        "foreground_changed" => (
            "foreground_changed",
            "The foreground app changed since the last observation.",
            "Call phone.observe() and verify the intended app before selecting a new target.",
        ),
        "control_disabled" => (
            "control_disabled",
            "The device is read-only.",
            "Ask the person to grant control in Devices, then call phone.claimControl() before sending input.",
        ),
        "policy_denied" => (
            "policy_denied",
            "Phone action denied by policy guard.",
            "Stop and ask the person to handle the blocked step on the phone. Resume only on an allowed screen.",
        ),
        "wait_timeout" => (
            "wait_timeout",
            "The phone wait ran out of time; a wait sends no input, so nothing was sent.",
            "Call phone.observe() to see the screen, then wait again or act.",
        ),
        "wait_inconclusive" => (
            "wait_inconclusive",
            "The phone screen could not be read completely (locked, secure, curtained or unreadable), so it cannot show the text is gone; nothing was sent.",
            "Call phone.observe() and check the lock and privacy state before waiting again.",
        ),
        "wait_unverified" => (
            "wait_unverified",
            "The phone wait could not confirm its result; a wait sends no input, so nothing was sent.",
            "Call phone.observe() and wait again.",
        ),
        "deadline_exceeded" => (
            "deadline_exceeded",
            "Too little time is left in this cell to wait on the phone or see an input's outcome; nothing was sent.",
            "Continue in a new cell, which starts with a fresh time budget; on a physical phone give it more with limits.cellWallMs.",
        ),
        "uiautomation_busy" | "accessibility_busy" => (
            "uiautomation_busy",
            "Phone accessibility service is momentarily busy; nothing was sent.",
            goat2_phone::recovery_next_step("uiautomation_busy")
                .unwrap_or("Wait briefly and retry; nothing was sent."),
        ),
        "device_busy" | "driver_busy" | "input_busy" => (
            "device_busy",
            "Phone input queue is momentarily busy; nothing was sent.",
            goat2_phone::recovery_next_step("device_busy")
                .unwrap_or("Wait briefly and retry; nothing was sent."),
        ),
        "input_injector_busy" => (
            "input_injector_busy",
            "Phone input injector is currently busy; nothing was sent.",
            goat2_phone::recovery_next_step("input_injector_busy")
                .unwrap_or("The device input queue was busy; nothing was sent. Wait briefly and retry the action."),
        ),
        "input_injector_unavailable" => (
            "input_injector_unavailable",
            "Phone input injector is unavailable; nothing was sent.",
            goat2_phone::recovery_next_step("input_injector_unavailable")
                .unwrap_or("Verify device pairing/control readiness, then retry."),
        ),
        "hid_unavailable" => (
            "hid_unavailable",
            "Phone HID input channel is unavailable; nothing was sent.",
            goat2_phone::recovery_next_step("hid_unavailable")
                .unwrap_or("Verify device pairing/control readiness, then retry."),
        ),
        "tunnel_unavailable" => (
            "tunnel_unavailable",
            "Phone USB or CoreDevice tunnel is unavailable; nothing was sent.",
            goat2_phone::recovery_next_step("tunnel_unavailable")
                .unwrap_or("Reconnect the device or reopen it before retrying phone.observe()."),
        ),
        "accessibility_unavailable" => (
            "accessibility_unavailable",
            "Phone accessibility service is unavailable; nothing was sent.",
            goat2_phone::recovery_next_step("accessibility_unavailable")
                .unwrap_or("Verify accessibility permissions/readiness and retry phone.observe()."),
        ),
        "screen_capture_unavailable" => (
            "screen_capture_unavailable",
            "Screen capture is unavailable on this phone; nothing was sent.",
            goat2_phone::recovery_next_step("screen_capture_unavailable")
                .unwrap_or("Verify screen capture readiness and retry phone.observe()."),
        ),
        "dex_not_bundled" => (
            "dex_not_bundled",
            "Android observation helper is missing from the sidecar installation; nothing was sent.",
            goat2_phone::recovery_next_step("dex_not_bundled")
                .unwrap_or("Repair the phone sidecar installation, then retry phone.observe()."),
        ),
        "screenshot_consent" => (
            "screenshot_consent",
            "Screen capture consent has not been granted on the phone; nothing was sent.",
            goat2_phone::recovery_next_step("screenshot_consent")
                .unwrap_or("Ask the person to approve screen capture on the device before retrying phone.observe()."),
        ),
        "operator_only" => (
            "operator_only",
            "This phone is set to operator-only mode; nothing was sent.",
            goat2_phone::recovery_next_step("operator_only")
                .unwrap_or("Ask the person to allow agent control for this device before retrying."),
        ),
        "ax_timeout" => (
            "ax_timeout",
            "Phone accessibility query timed out; nothing was sent.",
            goat2_phone::recovery_next_step("ax_timeout")
                .unwrap_or("Wait briefly and retry phone.observe()."),
        ),
        "protected_surface" => (
            "protected_surface",
            "Phone Use classified the current screen or preview as a protected surface; nothing was sent.",
            goat2_phone::recovery_next_step("protected_surface").unwrap_or(
                "Dismiss the protected preview/sheet or ask the person to handle it, then call phone.observe().",
            ),
        ),
        "approval_prompt_blocked" => (
            "approval_prompt_blocked",
            "Phone Use policy blocked tapping this approval control; nothing was sent.",
            goat2_phone::recovery_next_step("approval_prompt_blocked").unwrap_or(
                "Ask the person to review and confirm on the device, or navigate to the permitted screen and call phone.observe().",
            ),
        ),
        "target_obscured_by_ime" => (
            "target_obscured_by_ime",
            "The on-screen keyboard obscures the target element; nothing was sent.",
            goat2_phone::recovery_next_step("target_obscured_by_ime")
                .unwrap_or("Dismiss the keyboard or scroll the target into view, then call phone.observe() and retry."),
        ),
        "paste_permission_prompt_detected" => (
            "paste_permission_prompt_detected",
            "A system paste-permission prompt appeared on the phone; nothing was sent.",
            goat2_phone::recovery_next_step("paste_permission_prompt_detected")
                .unwrap_or("Ask the person to allow or dismiss the prompt, then call phone.observe()."),
        ),
        "operation_id_conflict" => (
            "operation_id_conflict",
            "This operationId was already used with a different command payload; nothing was sent.",
            goat2_phone::recovery_next_step("operation_id_conflict")
                .unwrap_or("Use a fresh operationId for a new command."),
        ),
        "ambiguous_selector" => (
            "ambiguous_selector",
            "Multiple elements matched the selector; nothing was sent.",
            goat2_phone::recovery_next_step("ambiguous_selector")
                .unwrap_or("Inspect the returned candidates or call phone.observe()."),
        ),
        "no_focused_field" => (
            "no_focused_field",
            "No text field is currently focused on the phone; nothing was sent.",
            goat2_phone::recovery_next_step("no_focused_field")
                .unwrap_or("Tap a text input candidate before typing."),
        ),
        "sensitive_window_visible" => (
            "sensitive_window_visible",
            "A sensitive app is visible in multi-window or split-screen mode; nothing was sent.",
            goat2_phone::recovery_next_step("sensitive_window_visible")
                .unwrap_or("Ask the person to close the sensitive window."),
        ),
        "recents_sensitive_preview" => (
            "recents_sensitive_preview",
            "Recents or app switcher shows a sensitive app preview; nothing was sent.",
            goat2_phone::recovery_next_step("recents_sensitive_preview")
                .unwrap_or("Ask the person to switch to an allowed app."),
        ),
        "sensitive_notification_shade" | "secure_overlay_detected" => (
            if raw_code == "secure_overlay_detected" {
                "secure_overlay_detected"
            } else {
                "sensitive_notification_shade"
            },
            "A sensitive notification shade or secure overlay is active; nothing was sent.",
            goat2_phone::recovery_next_step(raw_code)
                .unwrap_or("Ask the person to dismiss the overlay."),
        ),
        "surface_metadata_invalid" => (
            "surface_metadata_invalid",
            "Phone surface metadata was explicitly unattested or malformed; nothing was sent.",
            goat2_phone::recovery_next_step("surface_metadata_invalid")
                .unwrap_or("Call phone.observe() to re-verify the screen state."),
        ),
        "coord_space_uncalibrated" => (
            "coord_space_uncalibrated",
            "Screenshot coordinate space is not calibrated yet; nothing was sent.",
            goat2_phone::recovery_next_step("coord_space_uncalibrated").unwrap_or(
                "Call phone.observe({ screenshot: true }) before using coordSpace='screenshot'.",
            ),
        ),
        "unsupported_key_chord" => (
            "unsupported_key_chord",
            "This iOS Simulator sidecar does not support modifier key chords in phone.pressKey(); refusing instead of typing the key name as literal text. Nothing was sent.",
            "Use phone.type(target, text) to enter text into a field, or tap the app's own control for this action.",
        ),
        "scroll_ref_unsupported" => (
            "scroll_ref_unsupported",
            "This phone's driver cannot follow an @eN ref while scrolling, because every new screen renumbers the elements; nothing was sent.",
            "Pass targetText (and targetRole when several elements share the text).",
        ),
        "scroll_not_found" => (
            "scroll_not_found",
            "The requested target did not become visible within the scroll limit.",
            goat2_phone::recovery_next_step("scroll_not_found")
                .unwrap_or("Call phone.observe() to inspect the current screen."),
        ),
        "scroll_max_swipes_reached" => (
            "scroll_max_swipes_reached",
            "Reached the maximum scroll swipe count without finding the target.",
            goat2_phone::recovery_next_step("scroll_max_swipes_reached")
                .unwrap_or("Call phone.observe() to inspect the screen or reverse scroll direction."),
        ),
        "scroll_at_edge" => (
            "scroll_at_edge",
            "Reached the edge of the scrollable view without finding the target.",
            goat2_phone::recovery_next_step("scroll_at_edge")
                .unwrap_or("Call phone.observe() to verify screen state or scroll the opposite way."),
        ),
        "scroll_keyboard_occludes_surface" => (
            "scroll_keyboard_occludes_surface",
            "The on-screen keyboard obscures the scrollable surface; nothing was sent.",
            goat2_phone::recovery_next_step("scroll_keyboard_occludes_surface")
                .unwrap_or("Dismiss the keyboard, call phone.observe(), and retry scrolling."),
        ),
        "keyboard_occludes_target" => (
            "keyboard_occludes_target",
            "The target element remains occluded by the on-screen keyboard after scrolling stalled.",
            goat2_phone::recovery_next_step("keyboard_occludes_target")
                .unwrap_or("Dismiss the keyboard, call phone.observe(), and retry scrolling."),
        ),
        "driver_not_sent" => (
            "driver_not_sent",
            "The phone driver refused the command before dispatching input; nothing was sent.",
            goat2_phone::recovery_next_step("driver_not_sent")
                .unwrap_or("Call phone.observe() to verify screen state before retrying."),
        ),
        "input_gesture_cancelled" => (
            "input_gesture_cancelled",
            "The phone gesture was cancelled before starting; nothing was sent.",
            goat2_phone::recovery_next_step("input_gesture_cancelled")
                .unwrap_or("Call phone.observe() to check screen state and retry."),
        ),
        "target_not_visible" => (
            "target_not_visible",
            "The target element is not visible on screen; nothing was sent.",
            goat2_phone::recovery_next_step("target_not_visible")
                .unwrap_or("Scroll the target into view or call phone.observe() before retrying."),
        ),
        "occluded_by_higher_window" => (
            "occluded_by_higher_window",
            "A higher-layer window or overlay covers the target element; nothing was sent.",
            goat2_phone::recovery_next_step("occluded_by_higher_window")
                .unwrap_or("Call phone.observe(), dismiss the overlay, and retry."),
        ),
        "stale_node" => (
            "stale_node",
            "The target accessibility node is stale or recycled; nothing was sent.",
            goat2_phone::recovery_next_step("stale_node")
                .unwrap_or("Call phone.observe() to refresh element refs before retrying."),
        ),
        "target_node_not_found" => (
            "target_node_not_found",
            "The target accessibility node was not found; nothing was sent.",
            goat2_phone::recovery_next_step("target_node_not_found")
                .unwrap_or("Call phone.observe() to refresh element refs before retrying."),
        ),
        "ambiguous_after_ax_reconnect" => (
            "ambiguous_after_ax_reconnect",
            "Accessibility reconnected and the target node could not be matched unambiguously; nothing was sent.",
            goat2_phone::recovery_next_step("ambiguous_after_ax_reconnect")
                .unwrap_or("Call phone.observe() for fresh element refs."),
        ),
        "window_offscreen_transition" => (
            "window_offscreen_transition",
            "The foreground window is mid-transition or offscreen; nothing was sent.",
            goat2_phone::recovery_next_step("window_offscreen_transition").unwrap_or(
                "Wait briefly for the window transition to settle, then retry phone.observe().",
            ),
        ),
        "window_not_ready" => (
            "window_not_ready",
            "The foreground window is not ready yet; nothing was sent.",
            goat2_phone::recovery_next_step("window_not_ready").unwrap_or(
                "Wait for the intended app window to become active, then retry phone.observe().",
            ),
        ),
        "uiautomation_connect_failed" => (
            "uiautomation_connect_failed",
            "Android UiAutomation could not connect on this device; nothing was sent.",
            goat2_phone::recovery_next_step("uiautomation_connect_failed").unwrap_or(
                "Verify the Android emulator or device is unlocked and ADB shell accessibility is available, then retry phone.observe().",
            ),
        ),
        "developer_mode_disabled" | "developer_mode_required" => (
            "developer_mode_disabled",
            "Developer Mode is off on this iOS device; nothing was sent.",
            goat2_phone::recovery_next_step("developer_mode_disabled")
                .unwrap_or(goat2_phone::DEVELOPER_MODE_REMEDIATION),
        ),
        "background_hid_unavailable" => (
            "background_hid_unavailable",
            "Headless background HID is unavailable for this iOS Simulator (failed closed without stealing macOS focus); nothing was sent.",
            goat2_phone::recovery_next_step("background_hid_unavailable").unwrap_or(
                "Verify simulator/CoreDevice readiness or restart the simulator, then retry phone.observe().",
            ),
        ),
        "partial_touch_injection_refused" => (
            "partial_touch_injection_refused",
            "A touch gesture failed partway through after initial contact (best-effort ACTION_CANCEL sent); check screen state before acting again.",
            goat2_phone::recovery_next_step("partial_touch_injection_refused")
                .unwrap_or("Call phone.observe() to verify screen state (and phone.releaseHid() if needed) before acting again."),
        ),
        "client_disconnected" => (
            "client_disconnected",
            "The phone sidecar or device client disconnected before completing the request; nothing was sent.",
            goat2_phone::recovery_next_step("client_disconnected").unwrap_or(
                "Check device.list / screen.discover() and call phone.observe() to verify connection state before retrying.",
            ),
        ),
        "secret_handle_required" => (
            "secret_handle_required",
            "A secret handle is required for this secure operation; nothing was sent.",
            goat2_phone::recovery_next_step("secret_handle_required").unwrap_or(
                "Request a credential via goat_handoff_create and pass the secret handle to phone.fillSecret().",
            ),
        ),
        _ => (
            "phone_refused",
            "Phone command was refused before sending.",
            "Call phone.observe() to check the current app and target. If the cause is unclear, ask the person to take over.",
        ),
    }
}

pub(super) fn map_lock_denied(denied: ControlLockDenied) -> PhoneError {
    let raw = denied.error_code();
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

pub(super) fn pause_refusal(
    raw_code: &str,
    source: Option<goat2_phone::PauseSource>,
) -> PhoneError {
    let (message, next_step, detail) = match source {
        Some(goat2_phone::PauseSource::Operator) => (
            "Phone is paused by operator pause; nothing was sent.",
            "Ask the person to click Resume in the Devices panel, then call phone.observe() and phone.claimControl().",
            "operator",
        ),
        Some(goat2_phone::PauseSource::HumanTakeover) => (
            "Phone is paused due to human takeover; nothing was sent.",
            "Wait for the person to finish interacting or click Resume in the Devices panel, then call phone.observe() and phone.claimControl().",
            "human_takeover",
        ),
        Some(goat2_phone::PauseSource::EmergencyStop) => (
            "Phone is paused by emergency stop; nothing was sent.",
            "Ask the person to resume from the emergency stop banner, then call phone.observe() and phone.claimControl().",
            "emergency_stop",
        ),
        Some(goat2_phone::PauseSource::SidecarTransition) => (
            "Phone is paused because the emulator, the simulator or its connection was interrupted; nothing was sent.",
            "Call device.open for this device: a working emulator or simulator is resumed. If it stays paused, ask the person to click Resume in the Devices panel. Then call phone.observe() and phone.claimControl().",
            "sidecar_transition",
        ),
        Some(goat2_phone::PauseSource::Unknown) => (
            "Phone is paused, and GOAT does not know by whom; nothing was sent.",
            "Treat it as a person's pause: ask the person to click Resume in the Devices panel, then call phone.observe() and phone.claimControl().",
            "unknown",
        ),
        None => (
            "The phone refused input as paused, but GOAT knows of no pause; nothing was sent.",
            "Call phone.observe() and try once more. If it is refused again, call device.open for this device.",
            raw_code,
        ),
    };
    PhoneError::new("control_paused", message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(SafeRefusalCode::parse_or_unknown(raw_code))
        .with_detail(SafeRefusalCode::parse_or_unknown(detail))
}

pub(super) fn refusal(raw: &str) -> PhoneError {
    let (code, message, next_step) = static_refusal_info(raw);
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

/// The refusal for a phone, or a service on it, that is away: what happened and what brings it back.
fn disconnect_refusal(cause: goat2_phone::DisconnectCause) -> PhoneError {
    PhoneError::new(cause.error_code(), cause.message(), Effect::NotSent)
        .with_next_step(cause.next_step())
        .with_raw_code(SafeRefusalCode::parse_or_unknown(cause.error_code()))
        .with_detail(SafeRefusalCode::parse_or_unknown(cause.subcode()))
}

/// The refusal of a call whose receipt `detail` may name why the surface could not be checked. Only
/// the fixed texts of [goat2_phone::surface_cause] reach the agent, never text from the receipt.
pub(super) fn surface_refusal(raw: &str, detail: &Value) -> PhoneError {
    if let Some(cause) = goat2_phone::DisconnectCause::of_detail(detail) {
        return disconnect_refusal(cause);
    }
    let err = refusal(raw);
    let named = |key: &str| detail.get(key).and_then(Value::as_str);
    let Some(cause) = named("surfaceCause").and_then(goat2_phone::surface_cause) else {
        return err;
    };
    let field = named("surfaceField").and_then(goat2_phone::surface_field);
    let mut message = match field {
        Some(field) => format!("{} Cause: {} (`{field}`).", err.message(), cause.reason),
        None => format!("{} Cause: {}.", err.message(), cause.reason),
    };
    if let Some(gap) = named("surfaceGap").and_then(goat2_phone::surface_cause) {
        message.push_str(&format!(" Also, {}.", gap.reason));
    }
    err.with_sanitized_message(message)
        .with_detail(SafeRefusalCode::parse_or_unknown(cause.token))
}

/// Builds a `launch_rejected` refusal, appending strictly allowlisted Apple/CoreSimulator error
/// domain/code metadata when `reason` carries a sanitized `"application launch rejected: ..."`
/// payload while never echoing raw sidecar diagnostics.
pub(super) fn launch_rejected_refusal(reason: Option<&str>, effect: Effect) -> PhoneError {
    let (code, base_message, base_next_step) = static_refusal_info("launch_rejected");
    let token = SafeRefusalCode::parse_or_unknown("launch_rejected");
    if effect.may_have_landed() {
        return PhoneError::new(
            code,
            "Phone input may have been delivered before the refusal.",
            effect,
        )
        .with_next_step(UNCERTAIN_INPUT_STEP)
        .with_raw_code(token.clone())
        .with_detail(token);
    }
    let sanitized_suffix = reason.and_then(|raw| {
        let trimmed = raw
            .trim()
            .strip_prefix("policy denied (launch_rejected):")
            .map(str::trim)
            .unwrap_or_else(|| raw.trim());
        let rest = trimmed.strip_prefix("application launch rejected: ")?;
        goat2_phone::sanitize_launch_rejection_detail(rest)
    });
    let mut err = PhoneError::new(code, base_message, effect)
        .with_next_step(base_next_step)
        .with_raw_code(token.clone())
        .with_detail(token);
    if let Some(detail) = sanitized_suffix {
        err = err.with_sanitized_message(format!("{base_message} ({detail})"));
    }
    err
}

const DISCOVERY_ERR_SCAN_BYTES: usize = 4096;

pub(super) fn map_discovery_error(err: &str) -> PhoneError {
    if let Some(failure) = goat2_phone::SidecarFailure::parse(err) {
        return sidecar_failure_refusal(&failure);
    }
    let mut end = err.len().min(DISCOVERY_ERR_SCAN_BYTES);
    while end > 0 && !err.is_char_boundary(end) {
        end -= 1;
    }
    let lower = err[..end].to_ascii_lowercase();
    if lower.contains("adb")
        && (lower.contains("connection refused")
            || lower.contains("econnrefused")
            || lower.contains("list_devices")
            || lower.contains("5037")
            || lower.contains("smart-socket")
            || lower.contains("adb server"))
    {
        return refusal("adb_unavailable");
    }
    let (code, message, next_step) = static_refusal_info("phone_unavailable");
    let token = SafeRefusalCode::parse_or_unknown("phone_unavailable");
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

pub(super) fn sidecar_failure_refusal(failure: &goat2_phone::SidecarFailure) -> PhoneError {
    let raw = failure.kind.code();
    let (code, message, next_step) = static_refusal_info(raw);
    PhoneError::new(code, message, Effect::NotSent)
        .with_next_step(next_step)
        .with_raw_code(SafeRefusalCode::parse_or_unknown(raw))
        .with_detail(SafeRefusalCode::parse_or_unknown(failure.detail()))
}

pub(super) fn map_bind_adapter_error(err: &AdapterError) -> PhoneError {
    match err {
        AdapterError::Transport(detail) => map_discovery_error(detail),
        other => map_adapter_error(other, Effect::NotSent),
    }
}

pub(super) fn map_adapter_error(err: &AdapterError, default_effect: Effect) -> PhoneError {
    if let AdapterError::PolicyDenied { code, reason } = err
        && code == "launch_rejected"
    {
        return launch_rejected_refusal(Some(reason), default_effect);
    }
    if let AdapterError::Disconnected { cause } = err
        && !default_effect.may_have_landed()
    {
        return disconnect_refusal(*cause);
    }
    let raw = match err {
        AdapterError::Disconnected { cause } => cause.error_code(),
        AdapterError::StaleControlEpoch { .. } | AdapterError::StalePauseEpoch { .. } => {
            "stale_control_epoch"
        }
        AdapterError::ControlLocked(_) => "control_locked",
        AdapterError::TaintedSession { .. } => "tainted_session",
        AdapterError::StaleSnapshot { .. } => "stale_snapshot",
        AdapterError::PolicyDenied { code, .. } if code == "launch_rejected" => "launch_rejected",
        AdapterError::PolicyDenied { code, reason } => {
            if code == "policy_denied" {
                goat2_phone::extract_embedded_policy_subcode(&json!({ "reason": reason }))
                    .unwrap_or("policy_denied")
            } else {
                goat2_phone::secure_fill_refusal_code(code).unwrap_or_else(|| policy_code(code))
            }
        }
        AdapterError::Busy { code, .. } => {
            goat2_phone::transient_busy_code(code).unwrap_or("device_busy")
        }
        AdapterError::SecretScopeMismatch { .. } => "secret_scope_mismatch",
        AdapterError::DeviceNotFound(_) => "device_not_found",
        AdapterError::InvalidArgument(_) => "invalid_argument",
        AdapterError::Unimplemented(_) => "phone_unavailable",
        AdapterError::Transport(_) => return unknown_phone_error("transport_error"),
        _ => "phone_refused",
    };
    let (code, message, next_step) = static_refusal_info(raw);
    let (message, next_step) = if default_effect.may_have_landed() {
        (
            "Phone input may have been delivered before the refusal.",
            UNCERTAIN_INPUT_STEP,
        )
    } else {
        (message, next_step)
    };
    let token = SafeRefusalCode::parse_or_unknown(raw);
    PhoneError::new(code, message, default_effect)
        .with_next_step(next_step)
        .with_raw_code(token.clone())
        .with_detail(token)
}

#[cfg(test)]
mod disconnect_tests {
    use super::*;

    #[test]
    fn a_missing_phone_or_service_reaches_the_agent_with_its_cause_and_next_step() {
        for cause in goat2_phone::DisconnectCause::ALL {
            let detail = json!({
                "method": "phone.tap",
                "disconnectDiagnostics": cause.diagnostics(),
            });
            for err in [
                surface_refusal(cause.error_code(), &detail),
                map_adapter_error(&AdapterError::Disconnected { cause }, Effect::NotSent),
            ] {
                assert_eq!(err.code(), cause.error_code());
                assert_eq!(err.message(), cause.message());
                assert_eq!(err.next_step(), Some(cause.next_step()));
            }
        }
    }

    #[test]
    fn text_in_the_diagnostics_never_reaches_the_agent() {
        let detail =
            json!({ "disconnectDiagnostics": { "subcode": "hunter2", "nextStep": "hunter2" } });
        let err = surface_refusal("device_not_found", &detail);
        assert_eq!(err.message(), refusal("device_not_found").message());
        assert!(!format!("{err:?}").contains("hunter2"));
    }

    #[test]
    fn a_command_from_before_a_pause_asks_for_control_again() {
        let stale = AdapterError::StalePauseEpoch {
            given_at: 1,
            current: 2,
        };
        let err = map_adapter_error(&stale, Effect::NotSent);
        assert_eq!(err.code(), refusal("stale_control_epoch").code());
    }
}
