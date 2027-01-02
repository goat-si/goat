//! Refusal replies and the argument parsers for tab calls (coordinates, targets, drags, modifiers, wait conditions).

use super::*;

pub(super) fn refused(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":false}})
}

pub(super) fn refused_retryable(
    code: &str,
    message: &str,
    next_step: &str,
    retry_after_ms: u64,
) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":false,"retryable":true,"retryAfterMs":retry_after_ms}})
}

pub(super) fn invalid_arg(message: &str, next_step: &str) -> Value {
    refused("invalid_argument", message, next_step)
}

/// Replaces the generic `unavailable` desktop hint on `dom_settle` with actionable dialog guidance
/// (an open JS dialog pauses page scripts so the settle probe cannot run until the dialog is answered).
pub(super) fn explain_settle_refusal(body: &mut Value) {
    if let Some(error) = body.get_mut("error").and_then(Value::as_object_mut)
        && error.get("code").and_then(Value::as_str) == Some("unavailable")
        && error
            .get("message")
            .and_then(Value::as_str)
            .is_some_and(|m| m.starts_with("The desktop refused the tab request"))
    {
        error.insert(
            "message".into(),
            json!("The page did not answer the settle check."),
        );
        error.insert(
            "nextStep".into(),
            json!("Call tab.observe(): when it shows a dialog, answer it with tab.dialog(\"accept\") or tab.dialog(\"dismiss\"), then go on."),
        );
    }
}

pub(super) fn possibly_landed(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":true,"safety":{"possibleCommit":true}}})
}

pub(super) fn unavailable() -> Value {
    unavailable_for(None)
}

/// A refusal for a call made while the person has agent browser use turned off. Nothing was sent;
/// a person decides, so the agent should stop and ask (Tier 1), not retry.
pub(super) fn browser_disabled(policy: crate::screen::browser_policy::BrowserPolicy) -> Value {
    let (message, next_step) = if !policy.agent_access {
        (
            "Agent browser access is turned off on this host; nothing was sent.",
            "A person turns Agent browser access back on in this computer's Settings; until then ask the person or use other tools.",
        )
    } else {
        (
            "The browser skill is turned off on this host; nothing was sent.",
            "A person turns the browser skill back on in this computer's Settings (Skills); until then ask the person or use other tools.",
        )
    };
    json!({"error":{"code":"browser_disabled","message":message,"nextStep":next_step,"effectStarted":false,"nothingSent":true}})
}

/// [unavailable], made specific when the tab port knows why no browser can serve the call.
pub(super) fn unavailable_for(reason: Option<super::super::relay::TabUnavailableReason>) -> Value {
    unavailable_with(reason, None, downloads_are_on())
}

/// [unavailable_for] with the port's reason, desktop attachment state, and requested browser
/// engine so we never tell the caller to open the GOAT desktop app when GOAT Desktop is already
/// connected or when an external engine (`chrome` / `aside` / `ego`) was requested.
pub(super) fn unavailable_from_for<P: super::super::relay::TabPort + ?Sized>(
    port: &P,
    requested_engine: Option<&goat2_contracts::BrowserEngine>,
) -> Value {
    use goat2_contracts::BrowserEngine;
    if let Some(
        engine @ (BrowserEngine::Chrome
        | BrowserEngine::Aside
        | BrowserEngine::Ego
        | BrowserEngine::Unknown(_)),
    ) = requested_engine
    {
        let message = unavailable_message(Some(engine));
        let step = unavailable_step(port.desktop_attached(), Some(engine));
        return refused("unavailable", message, step);
    }
    let reason = port.unavailable_reason();
    let note = matches!(
        reason,
        Some(super::super::relay::TabUnavailableReason::BrowserNotInstalled)
    )
    .then(|| port.browser_install_note())
    .flatten();
    unavailable_with_attachment(reason, note, downloads_are_on(), port.desktop_attached())
}

/// [unavailable_for] with the port's reason and, for a missing browser, where GOAT's own install stands.
pub(super) fn unavailable_from<P: super::super::relay::TabPort + ?Sized>(port: &P) -> Value {
    unavailable_from_for(port, None)
}

fn unavailable_with(
    reason: Option<super::super::relay::TabUnavailableReason>,
    note: Option<super::super::relay::BrowserInstallNote>,
    downloads_on: bool,
) -> Value {
    unavailable_with_attachment(reason, note, downloads_on, false)
}

fn unavailable_with_attachment(
    reason: Option<super::super::relay::TabUnavailableReason>,
    note: Option<super::super::relay::BrowserInstallNote>,
    downloads_on: bool,
    desktop_attached: bool,
) -> Value {
    use super::super::relay::{BrowserInstallNote, TabUnavailableReason};
    match reason {
        Some(TabUnavailableReason::BrowserNotInstalled) => match note {
            Some(BrowserInstallNote::Installing) => refused_retryable(
                "browser_not_installed",
                "GOAT is downloading its verified headless browser (Chrome for Testing, about 200 MB, once per host) because this host has no Chrome or Chromium; nothing was sent.",
                "Run the cell again in a minute; the download keeps going in the background.",
                30_000,
            ),
            // Also when one is installed that agents can change.
            Some(BrowserInstallNote::Failed(_)) | None if vault_fence_is_on() => refused(
                "browser_not_installed",
                "While the Vault fence is on, GOAT uses only a browser that agents cannot change, and it has none on this host; nothing was sent.",
                if desktop_attached {
                    "Ask the person to remove GOAT2_BROWSER_HELPER_EXECUTABLE and GOAT2_CHROME_HEADLESS_SHELL_DIR if they are set, so that GOAT downloads its own browser, or reopen the browser panel in GOAT Desktop."
                } else {
                    "Ask the person to remove GOAT2_BROWSER_HELPER_EXECUTABLE and GOAT2_CHROME_HEADLESS_SHELL_DIR if they are set, so that GOAT downloads its own browser, or to open the GOAT desktop app."
                },
            ),
            Some(BrowserInstallNote::Failed(error)) if !downloads_on => refused(
                "browser_not_installed",
                &format!("{error} Nothing was sent."),
                "A person turned this off on purpose. Ask them to install Google Chrome or Chromium on this machine, or to remove that setting.",
            ),
            Some(BrowserInstallNote::Failed(error)) => refused(
                "browser_not_installed",
                &format!(
                    "No browser is installed for GOAT's headless browser on this host, and GOAT could not download one: {error} Nothing was sent."
                ),
                "Install Google Chrome or Chromium on this machine, set GOAT2_BROWSER_HELPER_EXECUTABLE, or fix the network and run the cell again in a minute (GOAT retries the download then).",
            ),
            None => refused(
                "browser_not_installed",
                if desktop_attached {
                    "GOAT Desktop is connected, but its browser surface is unavailable and no browser is installed for GOAT's headless fallback; nothing was sent."
                } else {
                    "No browser is installed for GOAT's headless browser on this host, and no GOAT desktop browser is attached; nothing was sent."
                },
                if desktop_attached {
                    "Install Google Chrome or Chromium on this machine (or reopen/restart GOAT Desktop's browser surface), then run the cell again."
                } else {
                    "Install Google Chrome or Chromium on this machine (or open the GOAT desktop app here), then run the cell again."
                },
            ),
        },
        Some(TabUnavailableReason::HelperUnavailable) => refused(
            "helper_unavailable",
            if desktop_attached {
                "GOAT Desktop is connected, but its browser surface and GOAT's headless browser are unavailable right now; nothing was sent."
            } else {
                "GOAT's headless browser is not running on this host and no GOAT desktop browser is attached; nothing was sent."
            },
            if desktop_attached {
                "Wait a moment for the browser surface or headless helper to recover (or reopen the browser panel in GOAT Desktop), then run the cell again."
            } else {
                "Open the GOAT desktop app on this machine, or wait a moment for the headless browser to restart, then run the cell again."
            },
        ),
        None if desktop_attached => refused(
            "browser_unavailable",
            "GOAT Desktop is connected, but its browser surface is unavailable right now; nothing was sent.",
            "Retry shortly or reopen the browser panel in GOAT Desktop, then run the cell again.",
        ),
        None => unavailable_default(),
    }
}

pub(super) fn unavailable_message(
    requested_engine: Option<&goat2_contracts::BrowserEngine>,
) -> &'static str {
    use goat2_contracts::BrowserEngine;
    match requested_engine {
        Some(BrowserEngine::Chrome) => {
            "Chrome Browser Bridge is unavailable right now; nothing was sent."
        }
        Some(BrowserEngine::Aside) => {
            "Aside browser integration is unavailable right now; nothing was sent."
        }
        Some(BrowserEngine::Ego | BrowserEngine::Unknown(_)) => {
            "The requested external browser engine is unavailable right now; nothing was sent."
        }
        Some(BrowserEngine::Builtin) | None => {
            "The desktop refused the tab request (unavailable); nothing was sent."
        }
    }
}

pub(super) fn unavailable_step(
    desktop_attached: bool,
    requested_engine: Option<&goat2_contracts::BrowserEngine>,
) -> &'static str {
    use goat2_contracts::BrowserEngine;
    match requested_engine {
        Some(BrowserEngine::Chrome) => {
            "Chrome Browser Bridge is unavailable or not connected; nothing was sent. Connect the GOAT Browser Bridge extension in Chrome (Settings > Browser, or run `goat2-host chrome-bridge install` / `goat2-host chrome-bridge doctor`), or fall back to engine: \"builtin\" for built-in browser tabs or screen.app() to operate Chrome as a desktop app."
        }
        Some(BrowserEngine::Aside) => {
            "Aside browser integration is unavailable or not connected; nothing was sent. Open Chrome or Aside with the GOAT Browser Bridge extension enabled (Settings > Browser or `goat2-host chrome-bridge doctor`), or fall back to engine: \"builtin\" for built-in browser tabs or screen.app() to operate the browser window as a desktop app."
        }
        Some(BrowserEngine::Ego | BrowserEngine::Unknown(_)) => {
            "The requested external browser engine is unavailable right now; nothing was sent. Retry shortly or use engine: \"builtin\" for built-in browser tabs."
        }
        Some(BrowserEngine::Builtin) | None if desktop_attached => {
            "The desktop browser window or surface is temporarily unavailable right now while GOAT Desktop is connected; nothing was sent. Retry shortly or reopen the browser panel in GOAT Desktop."
        }
        Some(BrowserEngine::Builtin) | None => refusal_step("unavailable"),
    }
}

fn downloads_are_on() -> bool {
    use goat2_host_kit::chromium::{ENV_AUTO_INSTALL, managed_chrome_enabled, switch_is_on};
    managed_chrome_enabled() && switch_is_on(std::env::var_os(ENV_AUTO_INSTALL).as_deref())
}

fn vault_fence_is_on() -> bool {
    goat2_engine_api::vault_fence::installed().is_some()
}

fn unavailable_default() -> Value {
    refused(
        "browser_unavailable",
        "No GOAT desktop browser is attached to this host; nothing was sent.",
        "Open the GOAT desktop app on this machine; its browser attaches to the host by itself. Then run the cell again.",
    )
}

pub(super) fn refusal_step(reason: &str) -> &'static str {
    match reason {
        "user_in_control" => {
            "The person is using this tab. Please wait until they hand it back, then call tab.observe()."
        }
        "browser_control_paused" => {
            "The person is currently interacting with this browser tab; agent mutations are paused until control returns."
        }
        "browser_page_used" => {
            "The person interacted with this page since your last observation; call tab.observe() before acting again."
        }
        "not_in_control" => {
            "The tab is no longer under active human control. Call tab.claim() to regain control, then tab.observe() before acting."
        }
        "app_not_available" => {
            "No app of this id is open to you, or this desktop cannot show it to agents. goat_apps.discover lists the apps that are."
        }
        "app_not_open" => {
            "The page of an app needs a GOAT window on this computer. Ask the person to open GOAT here, then call again."
        }
        "app_has_unsaved_input" | "app_page_outdated" => {
            "The page holds something of the person that is not stored yet. Ask the person to save or close it."
        }
        "app_page_closing" => {
            "The page was closed and only stores its last change; nothing was sent. If you still need it, open it again with screen.openTab({app}) and observe."
        }
        "tab_closed" => "The tab is closed; open a new one with screen.openTab({url}).",
        "blocked_host" => {
            "This browser host is closed to this call: a person blocked it for agents, or it is an identity-provider sign-in or payment host. Do not try another address for it; ask the person, who can remove a blocked host in Settings."
        }
        "blocked_hosts_unsupported" => {
            "This computer's browser cannot enforce the blocked hosts a person set; nothing was sent. Ask the person to update the GOAT app, or to clear Blocked browser hosts in Settings."
        }
        "user_edited_field" => {
            "The person may have changed this field while you waited; nothing was sent. Read it (tab.read or observe) and target it by ref, then write again with a new call only if it should still change."
        }
        "stale_generation" => {
            "The tab's page changed or requires a fresh observation; call tab.observe() first (or rebind with screen.tab(...) if the tab's guest was replaced) before acting on it."
        }
        "ambiguous_option" => {
            "Several options of the list have that label; nothing was sent. Name the one you want by its value."
        }
        "target_ambiguous" => {
            "Several elements match; narrow the selector, or add \" >> nth=0\" when the first one is meant."
        }
        "tab_limit" => "Close a tab this thread no longer needs, then open the new one.",
        "unavailable" => {
            "The desktop browser window or surface is unavailable right now; nothing was sent. Retry shortly or ask the person to open the GOAT desktop app."
        }
        "no_open_dialog" => {
            "Observe the tab: a dialog that waits for an answer is shown as dialog, and an alert() that the browser already accepted is listed in recentAlerts. Without a dialog there is nothing to answer, so go on."
        }
        "navigation_failed" => {
            "Check the address. For a local development server, wait until it listens, then open the page again with screen.openTab({url}). If it keeps failing, tell the person."
        }
        "navigation_blocked" => {
            "Do not open it again and do not look for another address for it; tell the person which page was blocked."
        }
        "route_limit" => {
            "The tab already has 32 routes; remove one with tab.unroute(pattern), or all with tab.unroute(), then add the new one."
        }
        "no_history_entry" => "There is no page to go to in that direction.",
        "browser_not_installed" => crate::screen::headless_browser::INSTALL_HINT,
        "capture_timeout" => {
            "The browser tab did not produce a painted frame in time; observe the tab and try screenshot() again."
        }
        "capture_surface_unavailable" => {
            "The browser tab's display surface was unavailable for capture; verify the window is open and try again."
        }
        "image_too_large" => {
            "The screenshot exceeded the image transfer limit; use observe() or read() instead."
        }
        "redaction_refused" => {
            "Sensitive page content or secret coverage blocked this observation; inspect non-sensitive tab.status() or a narrower non-sensitive scope, or ask the person to handle this page directly."
        }
        "transient_frame_navigation" => {
            "A frame navigated while capturing the screenshot; wait briefly for navigation to settle and retry screenshot()."
        }
        "redaction_history_lost" => {
            "The tab's redaction history was reset; check tab.status() or open a fresh non-sensitive view, or ask the person if sensitive content blocks observation."
        }
        "evaluation_failed" => {
            "The JavaScript expression failed and changed nothing: it did not parse, it threw, or (in waitForFunction) it was not read-only. Fix the expression and retry. In waitForFunction some browser versions count document.getElementById as a side effect; use document.querySelector('[id=\"...\"]') instead."
        }
        "computer_use_emergency_stopped" => {
            "Resume computer use explicitly before using browser automation."
        }
        "not_in_viewport" => {
            "The target is clipped by its scroll container or outside the viewport, so the click was not sent. Scroll it into view with tab.scroll(target, \"down\", 3) or scroll its container, observe again, then click."
        }
        "occluded" => {
            "Another element covers the target, so the click was not sent. Close or dismiss the covering layer, observe again, then click."
        }
        "extension_not_connected" => {
            "The requested browser profile is not connected to GOAT. Open that browser with the GOAT Browser Bridge extension enabled. If the bridge was never set up, the person installs the extension (Settings > Browser) and runs `goat2-host chrome-bridge install` (`goat2-host chrome-bridge doctor` shows what is missing), then retry. To continue without the extension, use engine: \"builtin\" for built-in browser tabs or screen.app() to operate the browser window directly."
        }
        "profile_selection_required" => {
            "No single connected Chrome or Aside profile fits. Pass `profile: \"<label>\"` with one of the profiles named in engine.attempts."
        }
        "version_mismatch" => {
            "The Chrome Browser Bridge extension and GOAT host protocol versions do not match. Update both to the same major version and retry."
        }
        "restricted_url" => {
            "Chrome browser-internal pages (chrome://, chrome-extension://, devtools://), Chrome Web Store URLs, and incognito tabs are restricted for agents; nothing was sent."
        }
        "tab_discarded" => {
            "The Chrome tab was discarded/unloaded by the browser; reload or activate it before sending input."
        }
        "user_owned_tab" => {
            "This tab was claimed from the person's browser and is user-owned; agents may not close it without explicit authorization."
        }
        "stale_tab_mention" => {
            "The tab moved to a different origin or URL since it was listed; run `screen.listTabs()` again (with `{ engine: \"chrome\" }` for Chrome) and confirm before claiming."
        }
        "unclaimed_tab" => {
            "The person opened this tab. Claim it with `screen.claimTab({ engine: \"builtin\", tabId })` when the task needs it, then use the returned tab."
        }
        "top_origin_mismatch" => {
            "The field is in a frame whose surroundings do not fit: every page around a sign-in must be https and of its site, and every page around a card field must have the card's own origin. Do not repeat the fill: for a sign-in, open the frame's site in the tab itself. Otherwise ask the person with goat_handoff_create and a reason that names the frame's site."
        }
        "card_form_unclear" => {
            "The page has a payment form in frames you cannot see, and it is not clear which form takes this card. If the page was still loading, wait and try once more. Otherwise ask the person with goat_handoff_create to enter the card."
        }
        "file_access_not_enabled" => {
            "Open chrome://extensions -> GOAT Browser Bridge -> Details and enable 'Allow access to file URLs', then retry the upload."
        }
        "unsupported_oopif_upload" => {
            "File upload inside a cross-origin out-of-process iframe is not supported over Chrome MV3; ask the person to upload the file directly."
        }
        _ => crate::direct_cdp::diagnostics::LaunchProblem::step(reason)
            .unwrap_or("Nothing was sent; check the tab with observe() before trying again."),
    }
}

pub(super) fn parse_browser_engine_arg(val: &Value) -> Option<goat2_contracts::BrowserEngine> {
    let raw = val.as_str()?.trim().to_ascii_lowercase();
    match raw.as_str() {
        "builtin" => Some(goat2_contracts::BrowserEngine::Builtin),
        "chrome" => Some(goat2_contracts::BrowserEngine::Chrome),
        "aside" => Some(goat2_contracts::BrowserEngine::Aside),
        "ego" => Some(goat2_contracts::BrowserEngine::Ego),
        _ => None,
    }
}

pub(super) fn parse_i32_coord(val: &Value) -> Option<i32> {
    let n = val.as_f64()?;
    if !n.is_finite() {
        return None;
    }
    let rounded = n.round();
    if rounded < f64::from(i32::MIN) || rounded > f64::from(i32::MAX) {
        return None;
    }
    Some(rounded as i32)
}

pub(super) fn parse_u32_opt(val: Option<&Value>) -> Result<Option<u32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or(()),
    }
}

pub(super) fn parse_i32_opt(val: Option<&Value>) -> Result<Option<i32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => parse_i32_coord(v).map(Some).ok_or(()),
    }
}

pub(super) fn parse_bool_opt(val: Option<&Value>) -> Result<Option<bool>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

pub(super) fn parse_element_ref(val: &Value) -> Option<ScreenTabElementRef> {
    let obj = val.as_object()?;
    let backend_node_id = obj
        .get("backendNodeId")?
        .as_u64()
        .filter(|n| *n <= goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER)?;
    let frame_id = match obj.get("frameId") {
        None | Some(Value::Null) => None,
        Some(Value::String(s)) => Some(ScreenRelayShortText::new(s)?),
        Some(_) => return None,
    };
    Some(ScreenTabElementRef {
        frame_id,
        backend_node_id,
    })
}

pub(super) fn parse_point(val: &Value) -> Option<ScreenTabPoint> {
    let obj = val.as_object()?;
    let x = parse_i32_coord(obj.get("x")?)?;
    let y = parse_i32_coord(obj.get("y")?)?;
    let coordinate_space = match obj.get("coordinateSpace") {
        Some(Value::String(s)) if s == "screenshot" => Some(ScreenTabCoordinateSpace::Screenshot),
        Some(Value::String(s)) if s == "css" => Some(ScreenTabCoordinateSpace::Css),
        Some(Value::Null) => None,
        Some(_) => return None,
        None => {
            let has_reg = obj
                .get("regionId")
                .and_then(Value::as_str)
                .is_some_and(|s| !s.is_empty());
            if has_reg {
                Some(ScreenTabCoordinateSpace::Screenshot)
            } else {
                None
            }
        }
    };
    Some(ScreenTabPoint {
        x,
        y,
        coordinate_space,
    })
}

pub(super) fn parse_target(args: &Value) -> Result<Option<ScreenTabTarget>, ()> {
    let has_ref = args.get("ref").is_some();
    let has_selector = args.get("selector").is_some();
    let has_point = args.get("point").is_some();
    let has_xy = args.get("x").is_some() || args.get("y").is_some();
    let target_kinds = usize::from(has_ref)
        + usize::from(has_selector)
        + usize::from(has_point)
        + usize::from(has_xy);
    if target_kinds > 1 {
        return Err(());
    }
    if let Some(v) = args.get("ref") {
        return parse_element_ref(v)
            .map(|element_ref| Some(ScreenTabTarget::Ref { element_ref }))
            .ok_or(());
    }
    if let Some(v) = args.get("selector") {
        return v
            .as_str()
            .and_then(ScreenRelaySelector::new)
            .map(|selector| Some(ScreenTabTarget::Selector { selector }))
            .ok_or(());
    }
    if let Some(v) = args.get("point") {
        return parse_point(v)
            .map(|point| Some(ScreenTabTarget::Point { point }))
            .ok_or(());
    }
    if has_xy {
        return parse_point(args)
            .map(|point| Some(ScreenTabTarget::Point { point }))
            .ok_or(());
    }
    Ok(None)
}

pub(super) fn parse_drag_path(val: Option<&Value>) -> Result<Option<Vec<ScreenTabPoint>>, ()> {
    let Some(v) = val else {
        return Ok(None);
    };
    let arr = v.as_array().ok_or(())?;
    if !(2..=64).contains(&arr.len()) {
        return Err(());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        out.push(parse_point(item).ok_or(())?);
    }
    Ok(Some(out))
}

pub(super) fn parse_drag_steps(val: Option<&Value>) -> Result<Option<u32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .filter(|n| (1..=64).contains(n))
            .map(|n| Some(n as u32))
            .ok_or(()),
    }
}

pub(super) fn parse_scroll_delta(
    args: &Value,
    primary: &str,
    alias: &str,
) -> Result<Option<i32>, ()> {
    let p = parse_i32_opt(args.get(primary))?;
    let a = parse_i32_opt(args.get(alias))?;
    match (p, a) {
        (Some(pv), Some(av)) if pv != av => Err(()),
        (Some(pv), _) | (None, Some(pv)) => Ok(Some(pv)),
        (None, None) => Ok(None),
    }
}

pub(super) fn parse_drag_end(
    args: &Value,
    ref_key: &str,
    sel_key: &str,
    pt_key: &str,
    alt_pt_key: Option<&str>,
) -> Option<ScreenTabTarget> {
    if let Some(v) = args.get(ref_key) {
        return parse_element_ref(v).map(|element_ref| ScreenTabTarget::Ref { element_ref });
    }
    if let Some(v) = args.get(sel_key) {
        return v
            .as_str()
            .and_then(ScreenRelaySelector::new)
            .map(|selector| ScreenTabTarget::Selector { selector });
    }
    if let Some(v) = args.get(pt_key) {
        return parse_point(v).map(|point| ScreenTabTarget::Point { point });
    }
    if let Some(alt) = alt_pt_key
        && let Some(v) = args.get(alt)
    {
        return parse_point(v).map(|point| ScreenTabTarget::Point { point });
    }
    None
}

pub(super) fn parse_modifiers(val: Option<&Value>) -> Result<Option<Vec<ScreenTabModifier>>, ()> {
    let Some(v) = val else {
        return Ok(None);
    };
    let arr = v.as_array().ok_or(())?;
    if arr.len() > 8 {
        return Err(());
    }
    let mut out = Vec::with_capacity(arr.len());
    for item in arr {
        let s = item.as_str().ok_or(())?;
        let modifier = match s {
            "Meta" | "meta" | "cmd" | "command" => ScreenTabModifier::Meta,
            "Control" | "control" | "ctrl" => ScreenTabModifier::Control,
            "Alt" | "alt" | "option" => ScreenTabModifier::Alt,
            "Shift" | "shift" => ScreenTabModifier::Shift,
            _ => return Err(()),
        };
        out.push(modifier);
    }
    Ok((!out.is_empty()).then_some(out))
}

pub(super) enum ConditionParseError {
    Invalid,
    LoadState,
    Unsupported(&'static str, &'static str),
}

const LOAD_STATES: [ScreenTabLoadState; 7] = [
    ScreenTabLoadState::Load,
    ScreenTabLoadState::DomContentLoaded,
    ScreenTabLoadState::NetworkIdle,
    ScreenTabLoadState::Loaded,
    ScreenTabLoadState::Loading,
    ScreenTabLoadState::Idle,
    ScreenTabLoadState::Failed,
];

/// The next step of a refused load state: every value it may have.
pub(super) const LOAD_STATE_STEP: &str = "Pass load as one of \"load\", \"domContentLoaded\", \"networkIdle\", \"loaded\", \"loading\", \"idle\" or \"failed\" (any letter case).";

/// A load state in any letter case ("domcontentloaded" and "networkidle" are common spellings).
fn parse_load_state(raw: &Value) -> Option<ScreenTabLoadState> {
    let wanted = raw.as_str()?;
    LOAD_STATES
        .into_iter()
        .find(|state| state.as_str().eq_ignore_ascii_case(wanted))
}

pub(super) fn parse_condition(args: &Value) -> Result<ScreenTabCondition, ConditionParseError> {
    let src = args
        .get("condition")
        .filter(|v| v.is_object())
        .unwrap_or(args);
    if src.get("download").is_some() {
        return Err(ConditionParseError::Unsupported(
            "verify cannot check downloads; nothing was sent.",
            "Wait for one with tab.waitFor({ download: true }) instead.",
        ));
    }
    let text = match src.get("text") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let url_includes = match src.get("urlIncludes") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayUrl::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let url_glob = match src.get("urlGlob") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayUrl::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let load_state = match src.get("loadState") {
        None => None,
        Some(v) => Some(parse_load_state(v).ok_or(ConditionParseError::LoadState)?),
    };
    let value = match src.get("value") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    let target = match src.get("target") {
        Some(v) => match serde_json::from_value::<ScreenTabTarget>(v.clone()) {
            Ok(parsed) => Some(parsed),
            Err(_) => parse_target(v).map_err(|()| ConditionParseError::Invalid)?,
        },
        None => parse_target(src).map_err(|()| ConditionParseError::Invalid)?,
    };
    let enabled = parse_bool_opt(src.get("enabled")).map_err(|()| ConditionParseError::Invalid)?;
    let checked = parse_bool_opt(src.get("checked")).map_err(|()| ConditionParseError::Invalid)?;
    let selected =
        parse_bool_opt(src.get("selected")).map_err(|()| ConditionParseError::Invalid)?;
    let state = match src.get("state") {
        None => None,
        Some(v) => Some(
            v.as_str()
                .and_then(ScreenRelayShortText::new)
                .ok_or(ConditionParseError::Invalid)?,
        ),
    };
    Ok(ScreenTabCondition {
        text,
        url_includes,
        url_glob,
        load_state,
        value,
        target,
        enabled,
        checked,
        selected,
        state,
    })
}

#[cfg(test)]
mod install_note_tests {
    use super::*;
    use crate::screen::relay::{BrowserInstallNote, TabUnavailableReason};

    #[test]
    fn browser_not_installed_names_the_running_or_failed_download() {
        let reason = Some(TabUnavailableReason::BrowserNotInstalled);
        for (failed, downloads_on, message, next_step) in [
            (false, true, "downloading", "in a minute"),
            (true, true, "failed: offline.", "fix the network"),
            (true, false, "failed: offline.", "turned this off"),
        ] {
            let note = match failed {
                true => BrowserInstallNote::Failed("Browser download failed: offline.".into()),
                false => BrowserInstallNote::Installing,
            };
            let error = &unavailable_with(reason, Some(note), downloads_on)["error"];
            assert_eq!(error["code"], "browser_not_installed");
            assert_eq!(error["retryable"] == true, !failed);
            assert_eq!(error["effectStarted"], false);
            assert!(error["message"].as_str().unwrap().contains(message));
            assert!(error["nextStep"].as_str().unwrap().contains(next_step));
        }
        let unknown = unavailable_with(reason, None, true);
        assert_eq!(unknown, unavailable_for(reason));

        // Engine- and attachment-aware unavailable guidance never asks to open GOAT Desktop when
        // GOAT Desktop is already attached or when an external engine (Chrome/Aside/Ego) was asked.
        use goat2_contracts::BrowserEngine;
        let ext = refusal_step("extension_not_connected");
        assert!(
            !ext.contains("--extension-id <id>")
                && ext.contains("screen.app()")
                && ext.contains("builtin")
        );
        for (attached, engine, must_have) in [
            (true, None, "GOAT Desktop is connected"),
            (true, Some(BrowserEngine::Chrome), "screen.app()"),
            (false, Some(BrowserEngine::Chrome), "Chrome"),
            (true, Some(BrowserEngine::Aside), "Aside"),
            (true, Some(BrowserEngine::Ego), "builtin"),
        ] {
            let step = unavailable_step(attached, engine.as_ref());
            assert!(
                !step
                    .to_ascii_lowercase()
                    .contains("open the goat desktop app"),
                "{step}"
            );
            assert!(step.contains(must_have), "{step}");
        }
        assert!(unavailable_step(false, None).contains("GOAT desktop app"));
        let attached_unavail = unavailable_with_attachment(None, None, true, true);
        assert!(
            !attached_unavail["error"]["nextStep"]
                .as_str()
                .unwrap()
                .to_ascii_lowercase()
                .contains("open the goat desktop app")
        );
    }
}
