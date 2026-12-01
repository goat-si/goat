//! Screen-cell tab calls routed through the desktop relay ([super::relay::TabPort]).
//!
//! The host keeps its own table of the tab targetRefs it minted for the current turn: a call
//! whose ref is not one of them (another turn, another thread, a forged or edited ref) is
//! refused before anything is sent. Only a refusal says nothing was sent; a request the desktop
//! did not answer may have landed and is never replayed.
use super::app_port::AppImage;
use super::relay::{TabPort, TabSend};
use base64::Engine as _;
use goat2_contracts::screen_relay::{
    ScreenRelayFilePath, ScreenRelayKey, ScreenRelaySelector, ScreenRelayShortText,
    ScreenRelayTabId, ScreenRelayText, ScreenRelayUrl, ScreenTabCondition, ScreenTabElementRef,
    ScreenTabHistoryDirection, ScreenTabModifier, ScreenTabMouseButton, ScreenTabNavPhase,
    ScreenTabOutcome, ScreenTabPoint, ScreenTabReceiptKind, ScreenTabRef, ScreenTabRequest,
    ScreenTabTarget, ScreenTabTextSelection,
};
use serde_json::{Value, json};
use std::sync::Mutex;
use tokio::time::Instant;

const PNG_SIGNATURE: [u8; 8] = [0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];

/// A tab targetRef the host minted for an open or select, and the desktop tab it names.
pub(super) struct StoredTab {
    minted: Value,
    tab: ScreenTabRef,
}

/// The tab methods the relay serves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum TabMethod {
    Open,
    Navigate,
    Back,
    Forward,
    Close,
    Observe,
    Logs,
    ListTabs,
    SelectTab,
    Claim,
    Keep,
    Reload,
    Status,
    ReadPage,
    Select,
    Evaluate,
    Dialog,
    Upload,
    Screenshot,
    Click,
    RightClick,
    Hover,
    TypeText,
    PressKey,
    Scroll,
    SetValue,
    Drag,
    SelectText,
    VerifyState,
    WaitFor,
}

impl TabMethod {
    /// The relayed method for a cell call: shared surface methods (observe, screenshot, click,
    /// etc.) route here only on a tab target (on an app target they belong to the app engine).
    pub(super) fn route(method: &str, tab_target: bool) -> Option<Self> {
        Some(match method {
            "open_tab" => Self::Open,
            "close_tab" => Self::Close,
            "navigate_tab" => Self::Navigate,
            "back_tab" => Self::Back,
            "forward_tab" => Self::Forward,
            "tab_logs" => Self::Logs,
            "list_tabs" => Self::ListTabs,
            "select_tab" => Self::SelectTab,
            "claim_tab" => Self::Claim,
            "keep_tab" => Self::Keep,
            "reload_tab" => Self::Reload,
            "tab_status" => Self::Status,
            "read_page" => Self::ReadPage,
            "select" => Self::Select,
            "tab_evaluate" => Self::Evaluate,
            "tab_dialog" => Self::Dialog,
            "tab_upload" => Self::Upload,
            "observe" if tab_target => Self::Observe,
            "screenshot" if tab_target => Self::Screenshot,
            "click" if tab_target => Self::Click,
            "right_click" if tab_target => Self::RightClick,
            "hover" if tab_target => Self::Hover,
            "type_text" if tab_target => Self::TypeText,
            "press_key" if tab_target => Self::PressKey,
            "scroll" if tab_target => Self::Scroll,
            "set_value" if tab_target => Self::SetValue,
            "drag" if tab_target => Self::Drag,
            "select_text" if tab_target => Self::SelectText,
            "verify_state" if tab_target => Self::VerifyState,
            "wait_for" if tab_target => Self::WaitFor,
            _ => return None,
        })
    }

    /// Whether the call can change the tab; only these can have landed.
    pub(super) fn effecting(self) -> bool {
        match self {
            Self::Observe
            | Self::Logs
            | Self::Screenshot
            | Self::VerifyState
            | Self::ListTabs
            | Self::SelectTab
            | Self::Status
            | Self::ReadPage
            | Self::WaitFor => false,
            Self::Open
            | Self::Close
            | Self::Navigate
            | Self::Back
            | Self::Forward
            | Self::Reload
            | Self::Claim
            | Self::Keep
            | Self::Click
            | Self::RightClick
            | Self::Hover
            | Self::TypeText
            | Self::PressKey
            | Self::Scroll
            | Self::SetValue
            | Self::Drag
            | Self::SelectText
            | Self::Select
            | Self::Dialog
            | Self::Upload
            | Self::Evaluate => true,
        }
    }
}

fn first_arg(frame: &Value) -> Value {
    frame["args"]
        .as_array()
        .and_then(|a| a.first())
        .cloned()
        .unwrap_or_else(|| json!({}))
}

/// Whether a call names a tab target (in the frame or its argument).
pub(super) fn is_tab_target(frame: &Value) -> bool {
    let kind =
        |v: Option<&Value>| v.and_then(|r| r.get("kind")).and_then(Value::as_str) == Some("tab");
    kind(frame.get("targetRef")) || kind(first_arg(frame).get("targetRef"))
}

pub(super) struct TabCallCtx<'a> {
    pub thread: &'a str,
    pub run_id: &'a str,
    pub turn_id: &'a str,
    pub deadline: Instant,
    pub return_bytes: usize,
    pub image_bytes: usize,
}

fn refused(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":false}})
}

fn invalid_arg(message: &str, next_step: &str) -> Value {
    refused("invalid_argument", message, next_step)
}

fn possibly_landed(code: &str, message: &str, next_step: &str) -> Value {
    json!({"error":{"code":code,"message":message,"nextStep":next_step,"effectStarted":true,"safety":{"possibleCommit":true}}})
}

fn unavailable() -> Value {
    refused(
        "browser_unavailable",
        "No GOAT desktop browser is attached to this host; nothing was sent.",
        "Open the GOAT desktop app on this machine; its browser attaches to the host by itself. Then run the cell again.",
    )
}

fn refusal_step(reason: &str) -> &'static str {
    match reason {
        "user_in_control" | "not_in_control" => {
            "The person controls this tab; wait until they hand it back, then observe it again."
        }
        "tab_closed" => "The tab is closed; open a new one with screen.openTab({url}).",
        "stale_generation" => {
            "The tab's page was replaced; take the tab again before acting on it."
        }
        "tab_limit" => "Close a tab this thread no longer needs, then open the new one.",
        "no_history_entry" => "There is no page to go to in that direction.",
        _ => "Nothing was sent; check the tab with observe() before trying again.",
    }
}

fn parse_i32_coord(val: &Value) -> Option<i32> {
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

fn parse_u32_opt(val: Option<&Value>) -> Result<Option<u32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v
            .as_u64()
            .and_then(|n| u32::try_from(n).ok())
            .map(Some)
            .ok_or(()),
    }
}

fn parse_i32_opt(val: Option<&Value>) -> Result<Option<i32>, ()> {
    match val {
        None => Ok(None),
        Some(v) => parse_i32_coord(v).map(Some).ok_or(()),
    }
}

fn parse_bool_opt(val: Option<&Value>) -> Result<Option<bool>, ()> {
    match val {
        None => Ok(None),
        Some(v) => v.as_bool().map(Some).ok_or(()),
    }
}

fn parse_element_ref(val: &Value) -> Option<ScreenTabElementRef> {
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

fn parse_point(val: &Value) -> Option<ScreenTabPoint> {
    let obj = val.as_object()?;
    let x = parse_i32_coord(obj.get("x")?)?;
    let y = parse_i32_coord(obj.get("y")?)?;
    Some(ScreenTabPoint { x, y })
}

fn parse_target(args: &Value) -> Result<Option<ScreenTabTarget>, ()> {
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
    if args.get("x").is_some() || args.get("y").is_some() {
        return parse_point(args)
            .map(|point| Some(ScreenTabTarget::Point { point }))
            .ok_or(());
    }
    Ok(None)
}

fn parse_drag_end(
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

fn parse_modifiers(val: Option<&Value>) -> Result<Option<Vec<ScreenTabModifier>>, ()> {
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

enum ConditionParseError {
    Invalid,
    Unsupported(&'static str, &'static str),
}

fn parse_condition(args: &Value) -> Result<ScreenTabCondition, ConditionParseError> {
    let src = args
        .get("condition")
        .filter(|v| v.is_object())
        .unwrap_or(args);
    if src.get("value").is_some() {
        return Err(ConditionParseError::Unsupported(
            "Waiting on field values is not supported on tabs yet; nothing was sent.",
            "Wait on text, url, load, target, enabled, checked, selected, or state instead.",
        ));
    }
    if src.get("download").is_some() {
        return Err(ConditionParseError::Unsupported(
            "Waiting on downloads is not supported on tabs yet; nothing was sent.",
            "Wait on text, url, load, or target instead.",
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
        Some(v) => Some(
            serde_json::from_value::<ScreenTabNavPhase>(v.clone())
                .map_err(|_| ConditionParseError::Invalid)?,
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
        target,
        enabled,
        checked,
        selected,
        state,
    })
}

fn png_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() < 24 || bytes.get(..8)? != PNG_SIGNATURE || bytes.get(12..16)? != b"IHDR" {
        return None;
    }
    let width = u32::from_be_bytes(bytes.get(16..20)?.try_into().ok()?);
    let height = u32::from_be_bytes(bytes.get(20..24)?.try_into().ok()?);
    Some((width, height))
}

fn store_screenshot_image(
    value: &Value,
    images: &Mutex<Vec<AppImage>>,
    image_bytes: usize,
    observation_id: String,
) -> Result<Value, Value> {
    let Some(encoded) = value.get("base64").and_then(Value::as_str) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot without image data.",
            "Take the screenshot again.",
        ));
    };
    let Ok(bytes) = base64::engine::general_purpose::STANDARD.decode(encoded) else {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that could not be decoded.",
            "Take the screenshot again.",
        ));
    };
    if !bytes.starts_with(&PNG_SIGNATURE) {
        return Err(refused(
            "invalid_image",
            "The desktop returned a screenshot that is not a valid PNG.",
            "Take the screenshot again.",
        ));
    }
    let ihdr = png_dimensions(&bytes);
    let width = value
        .get("width")
        .and_then(Value::as_u64)
        .or_else(|| ihdr.map(|(w, _)| u64::from(w)));
    let height = value
        .get("height")
        .and_then(Value::as_u64)
        .or_else(|| ihdr.map(|(_, h)| u64::from(h)));

    let mut held = images.lock().unwrap();
    let total: usize = held.iter().map(|i| i.bytes.len()).sum();
    if total.saturating_add(bytes.len()) > image_bytes {
        return Err(refused(
            "image_too_large",
            "The screenshot exceeded the cell's image limit.",
            "Raise the cell's imageBytes limit or take fewer screenshots.",
        ));
    }
    let image_ref = crate::util::new_id("img");
    held.push(AppImage {
        image_ref: image_ref.clone(),
        mime_type: "image/png",
        bytes,
    });
    let mut meta = json!({
        "imageRef": image_ref,
        "mimeType": "image/png",
        "observationId": observation_id,
        "regionId": crate::util::new_id("reg"),
    });
    if let Some(w) = width {
        meta["width"] = json!(w);
    }
    if let Some(h) = height {
        meta["height"] = json!(h);
    }
    Ok(meta)
}

struct OkReply {
    tab_ref: Option<ScreenTabRef>,
    value: Value,
    truncated: bool,
}

async fn send_and_unwrap(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    request: ScreenTabRequest,
    deadline: Instant,
    effecting: bool,
) -> Result<OkReply, (Value, bool)> {
    let outcome = match port.send(thread, request, deadline).await {
        TabSend::Unavailable => return Err((unavailable(), false)),
        TabSend::NotSent => {
            return Err((
                refused(
                    "not_sent",
                    "The tab request was not sent: the cell's deadline passed or the desktop reattached first; nothing was sent.",
                    "Run the step again if the cell has time left.",
                ),
                false,
            ));
        }
        TabSend::NoAnswer => {
            return Err(if effecting {
                (
                    possibly_landed(
                        "unknown_outcome",
                        "The desktop did not answer; the tab request may have taken effect.",
                        "Observe the tab before retrying; never resend blindly.",
                    ),
                    true,
                )
            } else {
                (
                    refused(
                        "no_answer",
                        "The desktop did not answer this read.",
                        "Read the tab again.",
                    ),
                    false,
                )
            });
        }
        TabSend::Answered(outcome) => outcome,
    };
    match outcome {
        // A refusal whose receipt says the request was dispatched (or is unknown) contradicts
        // itself: never nothing-sent.
        ScreenTabOutcome::Refused {
            receipt: Some(receipt),
            ..
        } if !matches!(receipt.kind, ScreenTabReceiptKind::Refused) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop's refusal carried a receipt that says the request was sent; it may have taken effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
        ScreenTabOutcome::Refused { reason, .. } => {
            let reason = serde_json::to_value(&reason)
                .ok()
                .and_then(|v| v.as_str().map(str::to_owned))
                .unwrap_or_else(|| "refused".into());
            let message =
                format!("The desktop refused the tab request ({reason}); nothing was sent.");
            Err((refused(&reason, &message, refusal_step(&reason)), false))
        }
        ScreenTabOutcome::Ok {
            tab_ref,
            value,
            truncated,
            ..
        } => Ok(OkReply {
            tab_ref,
            value: value.map(|v| v.as_value().clone()).unwrap_or(Value::Null),
            truncated,
        }),
        ScreenTabOutcome::Unknown { .. } | ScreenTabOutcome::Other(_) => Err(if effecting {
            (
                possibly_landed(
                    "unknown_outcome",
                    "The desktop cannot tell whether the tab request took effect.",
                    "Observe the tab before retrying; never resend blindly.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "no_answer",
                    "The desktop could not answer this read.",
                    "Read the tab again.",
                ),
                false,
            )
        }),
    }
}

/// The cell's view of a desktop observation (P3-B's Observation): numbered elements, the
/// indexed text and the host targetRef. Content stays as the desktop masked it.
fn observation(value: &Value, target_ref: &Value, generation: u64, cut: bool) -> Value {
    let observation_id = crate::util::new_id("obs");
    let target_id = target_ref.get("id").cloned().unwrap_or(Value::Null);
    let mut lines = Vec::new();
    let mut elements = Vec::new();
    for (i, element) in value["elements"]
        .as_array()
        .into_iter()
        .flatten()
        .enumerate()
    {
        let index = i + 1;
        let role = element["role"].as_str().unwrap_or("generic");
        if let Some(reason) = element["omitted"].as_str() {
            lines.push(format!("[{index}] {role} (omitted: {reason})"));
        } else {
            let mut line = format!("[{index}] {role}");
            if let Some(name) = element["name"].as_str() {
                line.push_str(&format!(" {name:?}"));
            }
            if let Some(text) = element["text"].as_str() {
                line.push(' ');
                line.push_str(text);
            }
            if let Some(href) = element["href"].as_str() {
                line.push_str(&format!(" -> {href}"));
            }
            if let Some(states) = element["states"].as_array().filter(|s| !s.is_empty()) {
                let states: Vec<&str> = states.iter().filter_map(Value::as_str).collect();
                line.push_str(&format!(" [{}]", states.join(", ")));
            }
            lines.push(line);
        }
        let mut entry = json!({
            "index": index,
            "role": role,
            "ref": {
                "targetId": target_id,
                "observationId": observation_id,
                "frameId": element["frameId"],
                "backendNodeId": element["backendNodeId"],
            }
        });
        if let Some(name) = element.get("name").filter(|n| n.is_string()) {
            entry["name"] = name.clone();
        }
        elements.push(entry);
    }
    let omitted: Vec<Value> = value["omitted"]["byReason"]
        .as_object()
        .into_iter()
        .flatten()
        .map(|(kind, count)| json!({"kind": kind, "count": count}))
        .collect();
    let mut shown = json!({
        "observationId": observation_id,
        "mode": "full",
        "url": value["url"],
        "title": value["title"],
        "targetRef": target_ref,
        "targetGeneration": generation,
        "surfaceGeneration": value["surfaceGeneration"],
        "truncated": cut || value["truncated"] == true,
        "omitted": omitted,
        "elements": elements,
        "indexedText": lines.join("\n"),
    });
    if let Some(dialog) = value.get("dialog").filter(|d| d.is_object()) {
        shown["dialog"] = dialog.clone();
    }
    shown
}

/// Mint a host-owned targetRef for a tab owned by this thread and record it in `bindings.tabs`.
fn mint_tab_binding(
    port: &dyn TabPort,
    thread: &goat2_contracts::ThreadId,
    ctx: &TabCallCtx<'_>,
    tab_ref: Option<ScreenTabRef>,
    reply_value: &Value,
    tabs: &Mutex<super::child::Bindings>,
    effecting: bool,
) -> Result<Value, (Value, bool)> {
    let thread_key = port.thread_key(thread);
    let Some(tab_ref) = tab_ref.filter(|t| {
        thread_key
            .as_ref()
            .is_some_and(|k| t.thread_id.as_str() == k.as_str())
    }) else {
        return Err(if effecting {
            (
                possibly_landed(
                    "invalid_reply",
                    "The desktop answered the open without a tab of this thread; a tab may have opened.",
                    "List the thread's tabs in the desktop before opening another.",
                ),
                true,
            )
        } else {
            (
                refused(
                    "invalid_reply",
                    "The desktop answered select_tab without a tab of this thread.",
                    "Call screen.listTabs() to inspect open tabs.",
                ),
                false,
            )
        });
    };
    let id = crate::util::new_id("target");
    let reference = json!({
        "kind": "tab",
        "environmentId": ctx.thread,
        "runId": ctx.run_id,
        "turnId": ctx.turn_id,
        "id": id,
        "generation": tab_ref.generation,
    });
    let mut tab_info = reply_value
        .get("tab")
        .and_then(Value::as_object)
        .or_else(|| reply_value.as_object())
        .cloned()
        .unwrap_or_default();
    tab_info.insert("tabId".into(), json!(tab_ref.tab_id));
    let mut out = json!({"targetRef": reference, "tab": Value::Object(tab_info)});
    if let Some(site_note) = reply_value.get("siteNote").filter(|s| s.is_string()) {
        out["siteNote"] = site_note.clone();
    }
    let mut table = tabs.lock().unwrap();
    if table.turn == ctx.turn_id {
        table.tabs.insert(
            id,
            StoredTab {
                minted: reference,
                tab: tab_ref,
            },
        );
    }
    Ok(out)
}

/// One relayed tab call. Returns the reply body ({result} or {error}) and whether its effect
/// may have landed.
pub(super) async fn call(
    port: Option<&dyn TabPort>,
    ctx: &TabCallCtx<'_>,
    method: TabMethod,
    frame: &Value,
    tabs: &Mutex<super::child::Bindings>,
    images: &Mutex<Vec<AppImage>>,
) -> (Value, bool) {
    let Some(port) = port else {
        return (unavailable(), false);
    };
    if !port.enabled() {
        return (
            refused(
                "browser_unavailable",
                "Desktop tab automation is switched off on this host; nothing was sent.",
                "Tab automation is switched off on this host (GOAT2_SCREEN_RELAY=0); remove that setting and restart the host, or use app targets.",
            ),
            false,
        );
    }
    let thread = goat2_contracts::ThreadId::new(ctx.thread);
    let args = first_arg(frame);
    // The tab this call names, resolved only from the host's own table.
    let resolve = || -> Option<(Value, ScreenTabRef)> {
        let target = frame.get("targetRef")?;
        if args.get("targetRef") != Some(target) {
            return None;
        }
        let table = tabs.lock().unwrap();
        if table.turn != ctx.turn_id {
            return None;
        }
        let stored = table.tabs.get(target.get("id")?.as_str()?)?;
        (stored.minted == *target).then(|| (stored.minted.clone(), stored.tab.clone()))
    };
    let stale = || {
        refused(
            "stale_reference",
            "The tab target is no longer valid; nothing was sent.",
            "Open the tab again with screen.openTab({url}) in this turn.",
        )
    };
    let url = || {
        args.get("url")
            .and_then(Value::as_str)
            .and_then(ScreenRelayUrl::new)
    };
    let bad_url = || {
        invalid_arg(
            "A url of 1 to 8192 characters without control characters is needed; nothing was sent.",
            "Pass a full url, for example http://localhost:3000.",
        )
    };
    let wants_observe_screenshot =
        method == TabMethod::Observe && args.get("screenshot") == Some(&Value::Bool(true));

    let (request, target) = match method {
        TabMethod::Open => match url() {
            Some(url) => (ScreenTabRequest::Open { url }, None),
            None => return (bad_url(), false),
        },
        TabMethod::ListTabs => (ScreenTabRequest::ListTabs {}, None),
        TabMethod::SelectTab => {
            if args.get("mentionId").is_some() || args.get("identity").is_some() {
                return (
                    refused(
                        "unsupported",
                        "Selecting a tab by mentionId or identity is not supported yet; nothing was sent.",
                        "Pass tabId or url from screen.listTabs().",
                    ),
                    false,
                );
            }
            let tab_id = match args.get("tabId") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayTabId::new) {
                    Some(id) => Some(id),
                    None => {
                        return (
                            invalid_arg(
                                "tabId must be a non-empty string without control characters; nothing was sent.",
                                "Pass a tabId from screen.listTabs().",
                            ),
                            false,
                        );
                    }
                },
            };
            let url = match args.get("url") {
                None => None,
                Some(v) => match v.as_str().and_then(ScreenRelayUrl::new) {
                    Some(u) => Some(u),
                    None => return (bad_url(), false),
                },
            };
            (ScreenTabRequest::SelectTab { tab_id, url }, None)
        }
        _ => {
            let Some((minted, tab_ref)) = resolve() else {
                return (stale(), false);
            };
            let request = match method {
                TabMethod::Navigate => match url() {
                    Some(url) => ScreenTabRequest::Navigate {
                        tab_ref: tab_ref.clone(),
                        url,
                    },
                    None => return (bad_url(), false),
                },
                TabMethod::Back | TabMethod::Forward => ScreenTabRequest::History {
                    tab_ref: tab_ref.clone(),
                    direction: if method == TabMethod::Back {
                        ScreenTabHistoryDirection::Back
                    } else {
                        ScreenTabHistoryDirection::Forward
                    },
                },
                TabMethod::Close => ScreenTabRequest::Close {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Observe => ScreenTabRequest::Observe {
                    tab_ref: tab_ref.clone(),
                    limits: None,
                },
                TabMethod::Logs => {
                    let since = match args.get("since") {
                        None => None,
                        Some(v) => match v.as_u64().filter(|n| *n < (1u64 << 53)) {
                            Some(n) => Some(n),
                            None => {
                                return (
                                    invalid_arg(
                                        "since must be a whole number; nothing was sent.",
                                        "Pass the next value an earlier logs() call returned.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Logs {
                        tab_ref: tab_ref.clone(),
                        since,
                    }
                }
                TabMethod::Click | TabMethod::RightClick => {
                    if args.get("checked").is_some() {
                        return (
                            refused(
                                "unsupported",
                                "click({checked}) is not supported on tabs yet; nothing was sent.",
                                "Inspect the control's checked state with observe() before clicking it.",
                            ),
                            false,
                        );
                    }
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "click requires a valid element ref, selector, or point; nothing was sent.",
                                    "Pass an observed element handle, CSS selector, or screenshot point.",
                                ),
                                false,
                            );
                        }
                    };
                    let button = if method == TabMethod::RightClick {
                        Some(ScreenTabMouseButton::Right)
                    } else {
                        match args.get("button") {
                            None => None,
                            Some(v) => match v.as_str() {
                                Some("left") => Some(ScreenTabMouseButton::Left),
                                Some("right") => Some(ScreenTabMouseButton::Right),
                                _ => {
                                    return (
                                        invalid_arg(
                                            "button must be \"left\" or \"right\"; nothing was sent.",
                                            "Omit button or pass \"left\" or \"right\".",
                                        ),
                                        false,
                                    );
                                }
                            },
                        }
                    };
                    let count = match args.get("count") {
                        None => None,
                        Some(v) => match v.as_u64().filter(|n| (1..=3).contains(n)) {
                            Some(n) => Some(n as u8),
                            None => {
                                return (
                                    invalid_arg(
                                        "count must be 1, 2, or 3; nothing was sent.",
                                        "Pass count: 1, 2, or 3.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                        return (
                            invalid_arg(
                                "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                                "Pass modifiers such as [\"cmd\"] or [\"shift\"].",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Click {
                        tab_ref: tab_ref.clone(),
                        target,
                        button,
                        count,
                        modifiers,
                    }
                }
                TabMethod::Hover => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "hover requires a valid element ref, selector, or point; nothing was sent.",
                                    "Pass an observed element handle, CSS selector, or screenshot point.",
                                ),
                                false,
                            );
                        }
                    };
                    ScreenTabRequest::Hover {
                        tab_ref: tab_ref.clone(),
                        target,
                    }
                }
                TabMethod::TypeText => {
                    let Some(text) = args
                        .get("text")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "type_text requires valid text without disallowed control characters; nothing was sent.",
                                "Pass a text string up to 65536 characters.",
                            ),
                            false,
                        );
                    };
                    let Ok(target) = parse_target(&args) else {
                        return (
                            invalid_arg(
                                "Invalid target for type_text; nothing was sent.",
                                "Pass an observed element handle, CSS selector, or omit target.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::TypeText {
                        tab_ref: tab_ref.clone(),
                        text,
                        target,
                    }
                }
                TabMethod::PressKey => {
                    let Some(key) = args
                        .get("key")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayKey::new)
                    else {
                        return (
                            invalid_arg(
                                "press_key requires a non-empty key name; nothing was sent.",
                                "Pass a key such as \"Enter\" or \"Tab\".",
                            ),
                            false,
                        );
                    };
                    let Ok(modifiers) = parse_modifiers(args.get("modifiers")) else {
                        return (
                            invalid_arg(
                                "modifiers must be an array of alt, ctrl, meta, or shift; nothing was sent.",
                                "Pass valid modifiers.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::PressKey {
                        tab_ref: tab_ref.clone(),
                        key,
                        modifiers,
                    }
                }
                TabMethod::Scroll => {
                    let Ok(target) = parse_target(&args) else {
                        return (
                            invalid_arg(
                                "Invalid target for scroll; nothing was sent.",
                                "Pass an observed element handle, CSS selector, point, or omit target.",
                            ),
                            false,
                        );
                    };
                    let Ok(delta_x) = parse_i32_opt(args.get("deltaX")) else {
                        return (
                            invalid_arg(
                                "deltaX must be a finite integer; nothing was sent.",
                                "Pass numeric scroll deltas.",
                            ),
                            false,
                        );
                    };
                    let Ok(delta_y) = parse_i32_opt(args.get("deltaY")) else {
                        return (
                            invalid_arg(
                                "deltaY must be a finite integer; nothing was sent.",
                                "Pass numeric scroll deltas.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Scroll {
                        tab_ref: tab_ref.clone(),
                        target,
                        delta_x,
                        delta_y,
                    }
                }
                TabMethod::SetValue => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "set_value requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(text) = args
                        .get("text")
                        .or_else(|| args.get("value"))
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "set_value requires a valid text string; nothing was sent.",
                                "Pass a string value (empty string is allowed to clear a field).",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::SetValue {
                        tab_ref: tab_ref.clone(),
                        target,
                        text,
                    }
                }
                TabMethod::Drag => {
                    let Some(from) = parse_drag_end(
                        &args,
                        "sourceRef",
                        "sourceSelector",
                        "point",
                        Some("sourcePoint"),
                    ) else {
                        return (
                            invalid_arg(
                                "drag requires a valid source target; nothing was sent.",
                                "Pass source and destination elements or points.",
                            ),
                            false,
                        );
                    };
                    let Some(to) = parse_drag_end(
                        &args,
                        "destinationRef",
                        "destinationSelector",
                        "toPoint",
                        None,
                    ) else {
                        return (
                            invalid_arg(
                                "drag requires a valid destination target; nothing was sent.",
                                "Pass source and destination elements or points.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Drag {
                        tab_ref: tab_ref.clone(),
                        from,
                        to,
                    }
                }
                TabMethod::SelectText => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "select_text requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(text) = args
                        .get("text")
                        .and_then(Value::as_str)
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "select_text requires a valid text string; nothing was sent.",
                                "Pass the text to select.",
                            ),
                            false,
                        );
                    };
                    let Ok(occurrence) = parse_u32_opt(args.get("occurrence")) else {
                        return (
                            invalid_arg(
                                "occurrence must be a non-negative integer; nothing was sent.",
                                "Pass a non-negative integer occurrence.",
                            ),
                            false,
                        );
                    };
                    let prefix = match args.get("prefix") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid prefix for select_text; nothing was sent.",
                                        "Pass a valid string prefix.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let suffix = match args.get("suffix") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid suffix for select_text; nothing was sent.",
                                        "Pass a valid string suffix.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let selection = match args.get("selection") {
                        None => None,
                        Some(v) => match v.as_str() {
                            Some("text") => Some(ScreenTabTextSelection::Text),
                            Some("cursor_before") => Some(ScreenTabTextSelection::CursorBefore),
                            Some("cursor_after") => Some(ScreenTabTextSelection::CursorAfter),
                            _ => {
                                return (
                                    invalid_arg(
                                        "selection must be \"text\", \"cursor_before\", or \"cursor_after\"; nothing was sent.",
                                        "Pass a valid selection mode.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::SelectText {
                        tab_ref: tab_ref.clone(),
                        target,
                        text,
                        occurrence,
                        prefix,
                        suffix,
                        selection,
                    }
                }
                TabMethod::VerifyState => {
                    let condition = match parse_condition(&args) {
                        Ok(condition) => condition,
                        Err(ConditionParseError::Unsupported(message, next_step)) => {
                            return (refused("unsupported", message, next_step), false);
                        }
                        Err(ConditionParseError::Invalid) => {
                            return (
                                invalid_arg(
                                    "Invalid verify_state condition; nothing was sent.",
                                    "Pass valid condition fields such as text, url, loadState, or target.",
                                ),
                                false,
                            );
                        }
                    };
                    ScreenTabRequest::VerifyState {
                        tab_ref: tab_ref.clone(),
                        condition: Box::new(condition),
                    }
                }
                TabMethod::WaitFor => {
                    let condition = match parse_condition(&args) {
                        Ok(condition) => condition,
                        Err(ConditionParseError::Unsupported(message, next_step)) => {
                            return (refused("unsupported", message, next_step), false);
                        }
                        Err(ConditionParseError::Invalid) => {
                            return (
                                invalid_arg(
                                    "Invalid wait_for condition; nothing was sent.",
                                    "Pass valid condition fields such as text, url, loadState, or target.",
                                ),
                                false,
                            );
                        }
                    };
                    let Ok(timeout_ms) = parse_u32_opt(args.get("timeoutMs")) else {
                        return (
                            invalid_arg(
                                "timeoutMs must be a non-negative integer; nothing was sent.",
                                "Pass timeoutMs in milliseconds.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::WaitFor {
                        tab_ref: tab_ref.clone(),
                        condition: Box::new(condition),
                        timeout_ms,
                    }
                }
                TabMethod::Screenshot => ScreenTabRequest::Screenshot {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Claim => ScreenTabRequest::Claim {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::Keep => {
                    let reason = match args.get("reason") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayShortText::new) {
                            Some(r) => Some(r),
                            None => {
                                return (
                                    invalid_arg(
                                        "reason must be a non-empty string up to 256 chars without control chars; nothing was sent.",
                                        "Pass a short reason or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Keep {
                        tab_ref: tab_ref.clone(),
                        reason,
                    }
                }
                TabMethod::Reload => {
                    let Ok(ignore_cache) = parse_bool_opt(args.get("ignoreCache")) else {
                        return (
                            invalid_arg(
                                "ignoreCache must be a boolean; nothing was sent.",
                                "Omit ignoreCache or pass true/false.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Reload {
                        tab_ref: tab_ref.clone(),
                        ignore_cache,
                    }
                }
                TabMethod::Status => ScreenTabRequest::Status {
                    tab_ref: tab_ref.clone(),
                },
                TabMethod::ReadPage => {
                    let Ok(max_chars) = parse_u32_opt(args.get("maxChars")) else {
                        return (
                            invalid_arg(
                                "maxChars must be a non-negative integer; nothing was sent.",
                                "Pass maxChars as a positive integer.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::ReadPage {
                        tab_ref: tab_ref.clone(),
                        max_chars,
                    }
                }
                TabMethod::Select => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "select requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed element handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let value = match args.get("value") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid option value for select; nothing was sent.",
                                        "Pass a string value or label.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    let label = match args.get("label") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid option label for select; nothing was sent.",
                                        "Pass a string value or label.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    if value.is_none() && label.is_none() {
                        return (
                            invalid_arg(
                                "select requires value or label; nothing was sent.",
                                "Pass value or label for the option to select.",
                            ),
                            false,
                        );
                    }
                    ScreenTabRequest::Select {
                        tab_ref: tab_ref.clone(),
                        target,
                        value,
                        label,
                    }
                }
                TabMethod::Evaluate => {
                    let Some(expression) = args
                        .get("expression")
                        .and_then(Value::as_str)
                        .filter(|s| !s.is_empty())
                        .and_then(ScreenRelayText::new)
                    else {
                        return (
                            invalid_arg(
                                "evaluate requires a non-empty JavaScript expression; nothing was sent.",
                                "Pass a JavaScript expression string.",
                            ),
                            false,
                        );
                    };
                    ScreenTabRequest::Evaluate {
                        tab_ref: tab_ref.clone(),
                        expression,
                    }
                }
                TabMethod::Dialog => {
                    let accept = match args.get("action").and_then(Value::as_str) {
                        Some("accept") => true,
                        Some("dismiss") => false,
                        _ => {
                            return (
                                invalid_arg(
                                    "dialog requires action \"accept\" or \"dismiss\"; nothing was sent.",
                                    "Pass \"accept\" or \"dismiss\".",
                                ),
                                false,
                            );
                        }
                    };
                    let prompt_text = match args.get("promptText") {
                        None => None,
                        Some(v) => match v.as_str().and_then(ScreenRelayText::new) {
                            Some(s) => Some(s),
                            None => {
                                return (
                                    invalid_arg(
                                        "Invalid promptText for dialog; nothing was sent.",
                                        "Pass a valid promptText string or omit it.",
                                    ),
                                    false,
                                );
                            }
                        },
                    };
                    ScreenTabRequest::Dialog {
                        tab_ref: tab_ref.clone(),
                        accept,
                        prompt_text,
                    }
                }
                TabMethod::Upload => {
                    let target = match parse_target(&args) {
                        Ok(Some(t)) => t,
                        _ => {
                            return (
                                invalid_arg(
                                    "upload requires a valid element ref or selector; nothing was sent.",
                                    "Pass an observed file input handle or CSS selector.",
                                ),
                                false,
                            );
                        }
                    };
                    let Some(arr) = args
                        .get("files")
                        .and_then(Value::as_array)
                        .filter(|a| (1..=16).contains(&a.len()))
                    else {
                        return (
                            invalid_arg(
                                "upload requires 1 to 16 file paths; nothing was sent.",
                                "Pass a non-empty array of local file paths (at most 16).",
                            ),
                            false,
                        );
                    };
                    let mut files = Vec::with_capacity(arr.len());
                    for item in arr {
                        let Some(path) = item.as_str().and_then(ScreenRelayFilePath::new) else {
                            return (
                                invalid_arg(
                                    "Each upload file path must be 1 to 4096 characters without control characters; nothing was sent.",
                                    "Pass valid file paths.",
                                ),
                                false,
                            );
                        };
                        files.push(path);
                    }
                    ScreenTabRequest::Upload {
                        tab_ref: tab_ref.clone(),
                        target,
                        files,
                    }
                }
                TabMethod::Open | TabMethod::ListTabs | TabMethod::SelectTab => {
                    unreachable!("handled above")
                }
            };
            (request, Some((minted, tab_ref)))
        }
    };

    let effecting = method.effecting();
    let ok = match send_and_unwrap(port, &thread, request, ctx.deadline, effecting).await {
        Ok(reply) => reply,
        Err(err) => return err,
    };

    let value = match method {
        TabMethod::Open | TabMethod::SelectTab => {
            match mint_tab_binding(port, &thread, ctx, ok.tab_ref, &ok.value, tabs, effecting) {
                Ok(bound) => bound,
                Err(err) => return err,
            }
        }
        TabMethod::Observe => {
            let (minted, tab) = target.expect("observe resolved a tab");
            if !ok.value.is_object() {
                return (
                    refused(
                        "invalid_reply",
                        "The desktop answered the observation without a page.",
                        "Read the tab again.",
                    ),
                    false,
                );
            }
            let mut obs = observation(&ok.value, &minted, tab.generation, ok.truncated);
            if wants_observe_screenshot {
                let shot_reply = match send_and_unwrap(
                    port,
                    &thread,
                    ScreenTabRequest::Screenshot { tab_ref: tab },
                    ctx.deadline,
                    false,
                )
                .await
                {
                    Ok(reply) => reply,
                    Err(err) => return err,
                };
                let obs_id = obs["observationId"].as_str().unwrap_or_default().to_owned();
                match store_screenshot_image(&shot_reply.value, images, ctx.image_bytes, obs_id) {
                    Ok(image_meta) => obs["image"] = image_meta,
                    Err(err) => return (err, false),
                }
            }
            obs
        }
        TabMethod::Screenshot => {
            let obs_id = crate::util::new_id("obs");
            match store_screenshot_image(&ok.value, images, ctx.image_bytes, obs_id) {
                Ok(image_meta) => image_meta,
                Err(err) => return (err, false),
            }
        }
        TabMethod::Logs => {
            let mut logs = json!({});
            for key in ["entries", "next", "dropped", "omitted"] {
                if let Some(field) = ok.value.get(key) {
                    logs[key] = field.clone();
                }
            }
            logs["truncated"] = json!(ok.truncated || ok.value["truncated"] == true);
            logs
        }
        TabMethod::ListTabs => {
            if ok.value.is_null() {
                json!({"tabs": []})
            } else {
                ok.value
            }
        }
        TabMethod::Status | TabMethod::ReadPage | TabMethod::VerifyState | TabMethod::WaitFor => {
            if ok.value.is_null() {
                json!({})
            } else {
                ok.value
            }
        }
        TabMethod::Evaluate => {
            if ok
                .value
                .as_object()
                .is_some_and(|o| o.contains_key("result"))
            {
                ok.value
            } else {
                json!({"result": ok.value})
            }
        }
        _ => {
            if ok.value.is_null() {
                json!({"sent": true})
            } else {
                ok.value
            }
        }
    };

    // Host backstop: a reply over the cell's return limit is refused, never cut; an effect stays.
    let size = serde_json::to_vec(&value).map_or(usize::MAX, |b| b.len());
    if size > ctx.return_bytes {
        let body = if effecting {
            possibly_landed(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Observe the tab before retrying.",
            )
        } else {
            refused(
                "reply_too_large",
                "The tab reply exceeded the cell's return limit.",
                "Raise the cell's returnBytes limit or read less.",
            )
        };
        return (body, effecting);
    }
    // A dispatch receipt proves only that the desktop sent the input, never that the page
    // observably changed; omit `c` so the prelude honestly reports `verdict: "unverifiable"`.
    (json!({"result": {"v": value}}), effecting)
}

#[cfg(test)]
mod tests {
    use crate::screen::app_port::{AppMethod, Effect, fake::FakeApp};
    use crate::screen::child::CellRequest;
    use crate::screen::relay::fake::{EPOCH, FakeDesktop, tab};
    use crate::screen::relay::{TabPort, TabRelay};
    use crate::screen::supervisor::Supervisor;
    use base64::Engine as _;
    use goat2_contracts::screen_relay::{
        ScreenRelayRequestId, ScreenRelayValue, ScreenTabOutcome, ScreenTabReceipt,
        ScreenTabReceiptKind, ScreenTabRequest, ScreenTabUnknownReason,
    };
    use serde_json::{Value, json};
    use std::sync::Arc;

    fn relay() -> Arc<TabRelay> {
        let relay = Arc::new(TabRelay::with_credential(
            crate::screen::relay::new_credential(),
        ));
        relay.set_environment("env".into());
        relay
    }

    fn supervisor(relay: &Arc<TabRelay>, app: Option<Arc<FakeApp>>) -> Supervisor {
        Supervisor::with_app_engine(
            crate::screen::test_support::ensure_helper(),
            app.map(|a| a as Arc<dyn crate::screen::app_port::AppEngine>),
        )
        .with_tab_port(Some(relay.clone() as Arc<dyn TabPort>))
    }

    async fn cell(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
    ) -> crate::screen::supervisor::CellResult {
        cell_with_limits(s, turn, id, code, json!({})).await
    }

    async fn cell_with_limits(
        s: &Supervisor,
        turn: &str,
        id: &str,
        code: &str,
        limits: Value,
    ) -> crate::screen::supervisor::CellResult {
        let request = CellRequest {
            run_id: "run",
            turn_id: turn,
            cell_id: id,
            code,
            reset: false,
            limits,
            wall_ms: 30_000,
        };
        s.run(s.admit("t").unwrap(), request).await.unwrap()
    }

    fn ok(value: Option<Value>) -> ScreenTabOutcome {
        ScreenTabOutcome::Ok {
            tab_ref: None,
            value: value.map(|v| ScreenRelayValue::new(v).unwrap()),
            truncated: false,
            receipt: None,
        }
    }

    /// Minimal valid 1x1 PNG (67 bytes).
    fn sample_png_bytes() -> Vec<u8> {
        vec![
            0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, // PNG signature
            0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, // IHDR length + type
            0x00, 0x00, 0x00, 0x01, 0x00, 0x00, 0x00, 0x01, // 1x1
            0x08, 0x02, 0x00, 0x00, 0x00, 0x90, 0x77, 0x53, 0xDE, // depth/color/crc
            0x00, 0x00, 0x00, 0x0C, 0x49, 0x44, 0x41, 0x54, // IDAT
            0x08, 0xD7, 0x63, 0xF8, 0xCF, 0xC0, 0x00, 0x00, 0x03, 0x01, 0x01, 0x00, 0x18, 0xDD,
            0x8D, 0xB4, // IDAT data + crc
            0x00, 0x00, 0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82, // IEND
        ]
    }

    fn sample_png_base64() -> String {
        base64::engine::general_purpose::STANDARD.encode(sample_png_bytes())
    }

    fn page() -> Value {
        json!({"version":1,"ref":{"threadId":"env:t","tabId":"tab-1","generation":1},"surfaceGeneration":2,
            "url":"http://localhost:3000/","title":"Home","frames":[],
            "elements":[
                {"frameId":"f","backendNodeId":5,"parentBackendNodeId":null,"role":"button","name":"Sign in"},
                {"frameId":"f","backendNodeId":6,"parentBackendNodeId":5,"role":"textbox","omitted":"sensitive"}],
            "truncated":false,"omitted":{"total":1,"byReason":{"sensitive":1}},"limits":{},"delivery":{}})
    }

    fn desktop(request: &ScreenTabRequest) -> Option<ScreenTabOutcome> {
        Some(match request {
            ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-1", 1)),
                value: None,
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::SelectTab { .. } => ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:t", "tab-2", 1)),
                value: ScreenRelayValue::new(json!({"tabId":"tab-2","owner":"agent"})),
                truncated: false,
                receipt: None,
            },
            ScreenTabRequest::Observe { .. } => ok(Some(page())),
            ScreenTabRequest::Screenshot { .. } => ok(Some(json!({
                "base64": sample_png_base64(),
                "width": 1280,
                "height": 800,
            }))),
            ScreenTabRequest::Logs { .. } => ok(Some(
                json!({"version":1,"entries":[{"seq":3,"timestamp":1,"kind":"console.log","text":"ready"}],
                "next":3,"truncated":false,"dropped":0,"omitted":0,"delivery":{"secret":"not for the cell"}}),
            )),
            ScreenTabRequest::WaitFor { .. } | ScreenTabRequest::VerifyState { .. } => {
                ok(Some(json!({"status": "met", "met": true})))
            }
            ScreenTabRequest::ListTabs {} => ok(Some(
                json!({"tabs":[{"tabId":"tab-1","url":"http://localhost:3000/"}]}),
            )),
            ScreenTabRequest::Status { .. } => ok(Some(
                json!({"url":"http://localhost:3000/","title":"Home","navPhase":"loaded"}),
            )),
            ScreenTabRequest::ReadPage { .. } => ok(Some(json!({"text":"Page body text"}))),
            ScreenTabRequest::Evaluate { .. } => ok(Some(json!({"result": 42}))),
            _ => ok(None),
        })
    }

    /// Dev S22's browser half against a fake desktop, mixed with app calls in one cell: open,
    /// goto, back, observe, logs and close each reach the desktop as their own op, app calls
    /// reach the app engine in order, and only the effecting tab calls count as possibly landed.
    #[tokio::test]
    async fn a_cell_drives_a_desktop_tab_and_an_app_through_the_relay() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let app = Arc::new(FakeApp::new());
        app.reply(
            AppMethod::ListApps,
            json!({"apps":[{"pid":42}]}),
            Effect::NotSent,
        );
        let s = supervisor(&relay, Some(app.clone()));
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const apps = await screen.list_apps(); \
            await t.goto('http://localhost:3000/b'); await t.back(); \
            const o = await t.observe(); const l = await t.logs({since: 0}); await t.close(); \
            return ({kind: t.kind, tabId: t.tabId, text: o.text, url: o.url, next: l.next, entries: l.entries.length, delivery: l.delivery, apps: apps.apps.length})").await;
        assert_eq!(
            result.frame["value"],
            json!({"kind":"tab","tabId":"tab-1","text":"[1] button \"Sign in\"\n[2] textbox (omitted: sensitive)",
                "url":"http://localhost:3000/","next":3,"entries":1,"apps":1}),
            "{}",
            result.frame
        );
        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, key, request)| {
                assert_eq!(key, "env:t");
                serde_json::to_value(&request).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            ["open", "navigate", "history", "observe", "logs", "close"]
        );
        assert_eq!(app.calls().len(), 1);
        // open 1, list_apps 2, goto 3, back 4, observe 5, logs 6, close 7
        assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4, 7]);
    }

    /// Golden single-cell E2E test: openTab -> observe -> typeText -> pressKey("Enter") -> waitFor -> screenshot()
    /// through Supervisor + TabRelay + FakeDesktop, asserting exact op sequence, confirmed receipts/verdicts,
    /// and decoded PNG AppImage matching the returned imageRef.
    #[tokio::test]
    async fn golden_single_cell_e2e_open_observe_type_press_wait_screenshot() {
        let relay = relay();
        let sent: Arc<std::sync::Mutex<Vec<(String, String, ScreenTabRequest)>>> = Arc::default();
        let sent_log = sent.clone();
        let weak = Arc::downgrade(&relay);
        let seq_cell = Arc::new(std::sync::OnceLock::<u64>::new());
        let seq_for_sink = seq_cell.clone();
        let sink: crate::screen::relay::RelaySink = Arc::new(move |frame, gate| {
            let (log, weak, seq) = (sent_log.clone(), weak.clone(), seq_for_sink.clone());
            tokio::spawn(async move {
                let mut frame = frame;
                if gate.admit(&mut frame).is_none() {
                    return;
                }
                let goat2_contracts::subscribe::HostFrame::ScreenTabRequest {
                    id,
                    thread_key,
                    request,
                    ..
                } = frame
                else {
                    return;
                };
                log.lock().unwrap().push((
                    id.as_str().to_owned(),
                    thread_key.as_str().to_owned(),
                    request.clone(),
                ));
                let dispatched = Some(ScreenTabReceipt {
                    kind: ScreenTabReceiptKind::Dispatched,
                    request_id: id.clone(),
                });
                let outcome = match &request {
                    ScreenTabRequest::Open { .. } => ScreenTabOutcome::Ok {
                        tab_ref: Some(tab("env:t", "tab-1", 1)),
                        value: None,
                        truncated: false,
                        receipt: dispatched,
                    },
                    ScreenTabRequest::TypeText { .. } | ScreenTabRequest::PressKey { .. } => {
                        ScreenTabOutcome::Ok {
                            tab_ref: None,
                            value: None,
                            truncated: false,
                            receipt: dispatched,
                        }
                    }
                    other => desktop(other).unwrap(),
                };
                if let (Some(relay), Some(seq)) = (weak.upgrade(), seq.get()) {
                    relay.reply(*seq, &id, outcome);
                }
            });
            true
        });
        let seq = relay.attach(
            goat2_contracts::screen_relay::ScreenRelayEpoch::new(EPOCH).unwrap(),
            sink,
        );
        seq_cell.set(seq).unwrap();

        let s = supervisor(&relay, None);
        let ticket = s.admit("t").unwrap();
        let ticket_images = ticket.images();
        let request = CellRequest {
            run_id: "run",
            turn_id: "turn",
            cell_id: "golden",
            code: "const t = await screen.openTab({url:'http://localhost:3000'}); \
                const o = await t.observe(); \
                const typed = await t.type('hello world', o.ref(2)); \
                const pressed = await t.press('Enter'); \
                const waited = await t.waitFor({text: 'Done'}, 2000); \
                const shot = await t.screenshot(); \
                return ({ typedVerdict: typed.verdict, pressedVerdict: pressed.verdict, met: waited.met, imageRef: shot.imageRef, mimeType: shot.mimeType, width: shot.width, height: shot.height })",
            reset: false,
            limits: json!({}),
            wall_ms: 30_000,
        };
        let result = s.run(ticket, request).await.unwrap();
        let val = &result.frame["value"];
        // A dispatch receipt never proves observable page change, so input verdicts stay unverifiable.
        assert_eq!(val["typedVerdict"], "unverifiable", "{}", result.frame);
        assert_eq!(val["pressedVerdict"], "unverifiable", "{}", result.frame);
        assert_eq!(val["met"], true, "{}", result.frame);
        assert_eq!(val["mimeType"], "image/png", "{}", result.frame);
        assert_eq!(val["width"], 1280, "{}", result.frame);
        assert_eq!(val["height"], 800, "{}", result.frame);
        let image_ref = val["imageRef"].as_str().expect("imageRef string");
        assert!(image_ref.starts_with("img_"), "{image_ref}");

        let ops: Vec<String> = sent
            .lock()
            .unwrap()
            .iter()
            .map(|(_, key, req)| {
                assert_eq!(key, "env:t");
                serde_json::to_value(req).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            [
                "open",
                "observe",
                "type_text",
                "press_key",
                "wait_for",
                "observe",
                "screenshot"
            ]
        );

        let held_images = ticket_images.lock().unwrap();
        assert_eq!(held_images.len(), 1);
        assert_eq!(held_images[0].image_ref, image_ref);
        assert_eq!(held_images[0].mime_type, "image/png");
        assert_eq!(held_images[0].bytes, sample_png_bytes());

        // Effecting calls: open (1), type_text (3), press_key (4); reads (observe 2, wait_for 5, observe+screenshot 6) are not.
        assert_eq!(result.possibly_landed_call_ids, vec![1, 3, 4]);
    }

    /// Review P1-4: unsupported prelude options (waitFor({value}), waitFor({download}),
    /// click({checked}), select_tab({mentionId})) are refused before anything leaves the host.
    #[tokio::test]
    async fn unsupported_prelude_options_are_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        let result = cell(
            &s,
            "turn",
            "unsupported-opts",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const out = []; \
            for (const step of [ \
                () => t.waitFor({value: 'abc'}), \
                () => t.waitFor({download: true}), \
                () => t.click('#box', {checked: true}), \
                () => screen.tab({mentionId: 'm-1'}) \
            ]) { \
                try { await step(); out.push(['ok', false]); } \
                catch (e) { out.push([e.code, e.nothingSent]); } \
            } \
            return out",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!([
                ["unsupported", true],
                ["unsupported", true],
                ["unsupported", true],
                ["unsupported", true]
            ]),
            "{}",
            result.frame
        );
        // Only the initial open reached the desktop; every unsupported option was refused pre-send.
        assert_eq!(desktop.requests().len(), 1);
        assert_eq!(result.possibly_landed_call_ids, vec![1]);
    }

    /// Exercises all remaining wired tab ops across two cells (staying under the 16-call per-cell cap).
    #[tokio::test]
    async fn all_remaining_wired_tab_ops_reach_desktop_with_expected_shapes() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);

        // Cell 1: listTabs, selectTab, observe, click, rightClick, hover, scroll, setValue, drag, selectText, verifyState
        let r1 = cell(
            &s,
            "turn-all",
            "c1",
            "const listed = await screen.listTabs(); \
            const t = await screen.tab('tab-2'); \
            screen.state.t = t; \
            const o = await t.observe(); \
            await t.click(o.ref(1), {count: 2, modifiers: ['cmd', 'shift']}); \
            await t.click('#btn', {button: 'right'}); \
            await t.hover(o.ref(1)); \
            await t.scroll(o.ref(1), 'down', 3); \
            await t.setValue(o.ref(2), ''); \
            await t.drag(o.ref(1), o.ref(2)); \
            await t.selectText(o.ref(2), 'abc', {occurrence: 0, prefix: 'p', suffix: 's', selection: 'cursor_before'}); \
            const verified = await screen.verify_state({targetRef: t.targetRef, text: 'ok', loadState: 'loaded'}); \
            return ({ listedCount: listed.tabs.length, tabId: t.tabId, verified: verified.status })",
        )
        .await;
        assert_eq!(
            r1.frame["value"],
            json!({"listedCount": 1, "tabId": "tab-2", "verified": "met"}),
            "{}",
            r1.frame
        );

        // Cell 2: claim, keep, reload, status, read, select, evaluate, dialog, upload, direct screenshot
        let r2 = cell(
            &s,
            "turn-all",
            "c2",
            "const t = screen.state.t; \
            await t.claim(); \
            await t.keep('deliverable'); \
            await t.reload(); \
            const st = await t.status(); \
            const rd = await t.read({maxChars: 500}); \
            await t.select({selector: '#country', value: 'US'}); \
            const ev = await t.evaluate('21 * 2'); \
            await t.dialog('accept', 'yes'); \
            await t.upload('#file', ['/tmp/demo.txt']); \
            const directShot = await screen.screenshot({targetRef: t.targetRef}); \
            return ({ title: st.title, body: rd.text, ev, shotMime: directShot.mimeType })",
        )
        .await;
        assert_eq!(
            r2.frame["value"],
            json!({"title": "Home", "body": "Page body text", "ev": 42, "shotMime": "image/png"}),
            "{}",
            r2.frame
        );

        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, _, req)| {
                serde_json::to_value(&req).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(
            ops,
            [
                "list_tabs",
                "select_tab",
                "observe",
                "click",
                "click",
                "hover",
                "scroll",
                "set_value",
                "drag",
                "select_text",
                "verify_state",
                "claim",
                "keep",
                "reload",
                "status",
                "read_page",
                "select",
                "evaluate",
                "dialog",
                "upload",
                "screenshot",
            ]
        );
    }

    #[tokio::test]
    async fn validation_oversized_image_forged_and_cross_thread_refs_return_nothing_sent() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, |req| match req {
            // Return a tab belonging to a DIFFERENT thread on SelectTab!
            ScreenTabRequest::SelectTab { .. } => Some(ScreenTabOutcome::Ok {
                tab_ref: Some(tab("env:other-thread", "tab-evil", 1)),
                value: None,
                truncated: false,
                receipt: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);

        // 1. Invalid args (empty upload files, bad dialog action, missing select value/label) never reach desktop.
        let r_invalid = cell(
            &s,
            "turn-sec",
            "sec1",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            const errs = []; \
            for (const fn of [ \
                () => t.upload('#f', []), \
                () => t.dialog('maybe'), \
                () => t.select({selector: '#s'}), \
                () => screen.click({targetRef: {kind: 'tab', id: 'forged', environmentId: 't', runId: 'run', turnId: 'turn-sec', generation: 1}, selector: '#btn'}), \
                () => screen.tab('tab-evil') \
            ]) { try { await fn() } catch (e) { errs.push([e.code, e.nothingSent]) } } \
            return errs",
        )
        .await;
        assert_eq!(
            r_invalid.frame["value"],
            json!([
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["invalid_argument", true],
                ["stale_reference", true],
                ["invalid_reply", true],
            ]),
            "{}",
            r_invalid.frame
        );
        // Also verify host-side tabs::call directly refuses a forged targetRef without reaching desktop.
        let forged_ref = json!({"kind":"tab","id":"forged","environmentId":"t","runId":"run","turnId":"turn-sec","generation":1});
        let forged_frame = json!({"method":"click","targetRef":forged_ref,"args":[{"targetRef":forged_ref,"selector":"#btn"}]});
        let ctx = super::TabCallCtx {
            thread: "t",
            run_id: "run",
            turn_id: "turn-sec",
            deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
            return_bytes: 65_536,
            image_bytes: 1_048_576,
        };
        let mut b = crate::screen::child::Bindings::default();
        b.turn = "turn-sec".into();
        let bindings = std::sync::Mutex::new(b);
        let images = std::sync::Mutex::new(Vec::new());
        let (body, landed) = super::call(
            Some(relay.as_ref()),
            &ctx,
            super::TabMethod::Click,
            &forged_frame,
            &bindings,
            &images,
        )
        .await;
        assert_eq!(body["error"]["code"], "stale_reference");
        assert_eq!(body["error"]["effectStarted"], false);
        assert!(!landed);
        // Only openTab and select_tab reached desktop; none of the 4 invalid/forged calls did.
        let ops: Vec<String> = desktop
            .requests()
            .into_iter()
            .map(|(_, _, r)| {
                serde_json::to_value(&r).unwrap()["op"]
                    .as_str()
                    .unwrap()
                    .to_owned()
            })
            .collect();
        assert_eq!(ops, ["open", "select_tab"]);

        // 2. Oversized image refused with image_too_large and nothingSent: true.
        let r_big = cell_with_limits(
            &s,
            "turn-sec",
            "sec2",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { await t.screenshot(); return 'ok' } catch (e) { return [e.code, e.nothingSent] }",
            json!({"imageBytes": 10}),
        )
        .await;
        assert_eq!(
            r_big.frame["value"],
            json!(["image_too_large", true]),
            "{}",
            r_big.frame
        );
    }

    #[tokio::test]
    async fn without_an_attached_desktop_tab_calls_say_how_to_attach_and_send_nothing() {
        let relay = relay();
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "try { return await screen.openTab({url:'http://localhost:3000'}) } catch (e) { return ({code: e.code, nothingSent: e.nothingSent, nextStep: e.nextStep}) }").await;
        assert_eq!(
            result.frame["value"]["code"], "browser_unavailable",
            "{}",
            result.frame
        );
        assert_eq!(result.frame["value"]["nothingSent"], true);
        assert!(
            result.frame["value"]["nextStep"]
                .as_str()
                .unwrap()
                .contains("GOAT desktop app")
        );
        assert!(result.possibly_landed_call_ids.is_empty());
    }

    /// An unknown answer is possibly landed (never nothingSent), and a desktop refusal is
    /// nothingSent with the desktop's reason.
    #[tokio::test]
    async fn unknown_is_possibly_landed_and_only_a_refusal_is_nothing_sent() {
        let relay = relay();
        let _desktop = FakeDesktop::attach(&relay, |request| match request {
            ScreenTabRequest::Navigate { .. } => Some(ScreenTabOutcome::Unknown {
                reason: ScreenTabUnknownReason::LostChannel,
            }),
            ScreenTabRequest::History { .. } => Some(ScreenTabOutcome::Refused {
                reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::UserInControl,
                receipt: None,
            }),
            other => desktop(other),
        });
        let s = supervisor(&relay, None);
        let result = cell(&s, "turn", "a", "const t = await screen.openTab({url:'http://localhost:3000'}); const out = []; \
            for (const step of [() => t.goto('http://x.test'), () => t.back()]) { try { await step() } catch (e) { out.push([e.code, e.nothingSent]) } } return out").await;
        assert_eq!(
            result.frame["value"],
            json!([["unknown_outcome", false], ["user_in_control", true]]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }

    /// A tab kept in screen.state from an earlier turn is refused by the host before anything
    /// is sent (its targetRef names the old turn).
    #[tokio::test]
    async fn a_tab_from_an_earlier_turn_is_refused_before_sending() {
        let relay = relay();
        let desktop = FakeDesktop::attach(&relay, desktop);
        let s = supervisor(&relay, None);
        cell(
            &s,
            "turn-1",
            "a",
            "screen.state.t = await screen.openTab({url:'http://localhost:3000'}); return 1",
        )
        .await;
        let result = cell(
            &s,
            "turn-2",
            "b",
            "try { return await screen.state.t.observe() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["stale_reference", true]),
            "{}",
            result.frame
        );
        assert_eq!(
            desktop.requests().len(),
            1,
            "only the first turn's open left the host"
        );
    }

    /// Answers open with a tab and every other request with one fixed outcome.
    struct Fixed(ScreenTabOutcome);
    #[async_trait::async_trait]
    impl TabPort for Fixed {
        fn thread_key(
            &self,
            thread: &goat2_contracts::ThreadId,
        ) -> Option<goat2_contracts::screen_relay::ScreenRelayThreadKey> {
            goat2_contracts::screen_relay::ScreenRelayThreadKey::new(format!(
                "env:{}",
                thread.as_str()
            ))
        }
        async fn send(
            &self,
            _: &goat2_contracts::ThreadId,
            request: ScreenTabRequest,
            _: tokio::time::Instant,
        ) -> crate::screen::relay::TabSend {
            crate::screen::relay::TabSend::Answered(match request {
                ScreenTabRequest::Open { .. } => desktop(&request).unwrap(),
                _ => self.0.clone(),
            })
        }
    }

    /// Review P2 (9741043c): a refusal whose receipt says dispatched is not nothing-sent; the
    /// effecting call stays possibly landed.
    #[tokio::test]
    async fn a_refusal_with_a_dispatched_receipt_is_possibly_landed() {
        let receipt = ScreenTabReceipt {
            kind: ScreenTabReceiptKind::Dispatched,
            request_id: ScreenRelayRequestId::new(format!("{}.host0123456789abcdef-1:2", EPOCH))
                .unwrap(),
        };
        let port = Arc::new(Fixed(ScreenTabOutcome::Refused {
            reason: goat2_contracts::screen_relay::ScreenTabRefusalReason::TabClosed,
            receipt: Some(receipt),
        }));
        let s = Supervisor::with_app_engine(crate::screen::test_support::ensure_helper(), None)
            .with_tab_port(Some(port as Arc<dyn TabPort>));
        let result = cell(
            &s,
            "turn",
            "a",
            "const t = await screen.openTab({url:'http://localhost:3000'}); \
            try { return await t.back() } catch (e) { return [e.code, e.nothingSent] }",
        )
        .await;
        assert_eq!(
            result.frame["value"],
            json!(["unknown_outcome", false]),
            "{}",
            result.frame
        );
        assert_eq!(result.possibly_landed_call_ids, vec![1, 2]);
    }
}
