//! Driver reply envelopes: withheld screenshots, typed automation and manifest refusals, image sizes.

use super::*;

/// Maximum decoded size accepted for a computer-use screenshot image block (`25 MiB`, GOAT 1
/// `ComputerUseDriverReply.ts` `COMPUTER_USE_SCREENSHOT_MAX_BYTES`, `DF-408`).
pub const COMPUTER_USE_SCREENSHOT_MAX_BYTES: usize = 25 * 1024 * 1024;

pub(super) const PNG_MAGIC: &[u8] = &[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A];
pub(super) const JPEG_MAGIC: &[u8] = &[0xFF, 0xD8, 0xFF];

/// Validates a driver MCP image block (`mimeType` + base64 `data`) BEFORE decoding the full payload
/// (`DF-408`, GOAT 1 `ComputerUseDriverReply.ts` `withheldReason`):
/// - MIME type must be `image/png` or `image/jpeg` (case-insensitive);
/// - `data` must be valid standard base64 with decoded size `<= 25 MiB`;
/// - Decoded leading bytes must match the declared PNG or JPEG magic bytes.
///
/// Returns `None` when the image may pass, or `Some(reason)` when it must be withheld.
pub fn withheld_screenshot_reason(mime_type: &str, data_base64: &str) -> Option<&'static str> {
    use base64::Engine as _;

    let (canonical_mime, expected_magic): (&'static str, &'static [u8]) =
        match mime_type.trim().to_ascii_lowercase().as_str() {
            "image/png" => ("image/png", PNG_MAGIC),
            "image/jpeg" => ("image/jpeg", JPEG_MAGIC),
            _ => return Some("it is not a PNG or JPEG image"),
        };

    let bytes = data_base64.as_bytes();
    if bytes.is_empty() || !bytes.len().is_multiple_of(4) {
        return Some("its data is not base64");
    }
    let padding = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let body = &bytes[..bytes.len() - padding];
    if !body
        .iter()
        .all(|b| b.is_ascii_alphanumeric() || *b == b'+' || *b == b'/')
    {
        return Some("its data is not base64");
    }
    let decoded_len = (bytes.len() / 4).saturating_mul(3).saturating_sub(padding);
    if decoded_len > COMPUTER_USE_SCREENSHOT_MAX_BYTES {
        return Some("it is larger than 25 MiB");
    }
    // Decode only the first 16 base64 characters (12 bytes) to verify magic bytes in O(1).
    let head_end = bytes.len().min(16);
    let Ok(head) = base64::engine::general_purpose::STANDARD.decode(&bytes[..head_end]) else {
        return Some("its data is not base64");
    };
    if !head.starts_with(expected_magic) {
        return Some(if canonical_mime == "image/png" {
            "its bytes are not image/png"
        } else {
            "its bytes are not image/jpeg"
        });
    }
    None
}

/// Who holds macOS Automation consent on this host (GOAT 1 `ComputerUseAutomationRefusal.ts`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AutomationHolder {
    Helper,
    App,
}

impl AutomationHolder {
    pub(super) fn as_wire(self) -> &'static str {
        match self {
            Self::Helper => "helper",
            Self::App => "app",
        }
    }

    pub(super) fn display_name(self) -> &'static str {
        match self {
            Self::Helper => "GOAT Computer Use",
            Self::App => "GOAT",
        }
    }
}

pub(super) fn extract_automation_refusal_detail(
    structured: &serde_json::Map<String, Value>,
) -> Option<&'static str> {
    let map_code = |code: &str| match code {
        "automation_denied" => Some("automation_not_allowed"),
        "automation_timeout" => Some("automation_pending"),
        _ => None,
    };
    let nested = structured.get("refusal").and_then(Value::as_object);
    for candidate in [
        structured.get("code").and_then(Value::as_str),
        structured.get("cause").and_then(Value::as_str),
        nested.and_then(|r| r.get("code")).and_then(Value::as_str),
    ]
    .into_iter()
    .flatten()
    {
        if let Some(detail) = map_code(candidate) {
            return Some(detail);
        }
    }
    if structured.get("code").and_then(Value::as_str) == Some("background_unavailable")
        && let Some(msg) = nested
            .and_then(|r| r.get("message"))
            .and_then(Value::as_str)
        && let Some(rest) = msg.split("scripting interface did not complete (").nth(1)
        && let Some((cause, _)) = rest.split_once(": ")
    {
        return map_code(cause);
    }
    None
}

/// Port of GOAT 1 `ComputerUseAutomationRefusal.ts` (`DF-408`): adds GOAT's typed refusal
/// (`automation_not_allowed` -> `permissionsNotGranted`, `automation_pending` ->
/// `permissionsPending`), `block`, and guidance note when the driver refused a call for macOS
/// Automation consent.
pub fn type_automation_refusal(
    envelope: &mut Value,
    holder: Option<AutomationHolder>,
    target_bundle_id: Option<&str>,
) {
    let Some(holder) = holder else {
        return;
    };
    let Some(result) = envelope.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let Some(structured) = result.get("structuredContent").and_then(Value::as_object) else {
        return;
    };
    let marked_refused = match structured.get("effect") {
        None => structured.get("status").and_then(Value::as_str) == Some("refused"),
        Some(effect) => effect.as_str() == Some("refused"),
    };
    if !marked_refused {
        return;
    }
    let Some(detail) = extract_automation_refusal_detail(structured) else {
        return;
    };
    let refused = if detail == "automation_not_allowed" {
        "permissionsNotGranted"
    } else {
        "permissionsPending"
    };
    let target = target_bundle_id
        .filter(|s| !s.trim().is_empty())
        .map(str::to_owned)
        .or_else(|| {
            structured
                .get("app")
                .or_else(|| structured.get("bundle_id"))
                .or_else(|| structured.get("bundleId"))
                .and_then(Value::as_str)
                .filter(|s| !s.trim().is_empty())
                .map(str::to_owned)
        });
    let mut block = serde_json::Map::new();
    block.insert(
        "reason".into(),
        Value::String("permissionsNotGranted".into()),
    );
    block.insert("missing".into(), serde_json::json!(["automation"]));
    block.insert("holder".into(), Value::String(holder.as_wire().into()));
    if let Some(ref t) = target {
        block.insert("target".into(), Value::String(t.clone()));
    }
    let holder_name = holder.display_name();
    let note = if detail == "automation_not_allowed" {
        let target_label = target.as_deref().unwrap_or("the target app");
        format!(
            "GOAT: macOS Automation permission is off for {holder_name} to control {target_label} (System Settings > Privacy & Security > Automation). Tell the person which app it is, and do not try this route again until they say they have allowed it."
        )
    } else {
        let target_label = target.as_deref().unwrap_or("The app");
        format!(
            "GOAT: {target_label} did not answer the Apple Events in time; macOS may be showing its Automation prompt for {holder_name} on this Mac. Ask the person to answer it, observe the window, then try once more."
        )
    };
    if let Some(structured_mut) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured_mut.insert("refused".into(), Value::String(refused.into()));
        structured_mut.insert("detail".into(), Value::String(detail.into()));
        if let Some(t) = target {
            structured_mut.insert("app".into(), Value::String(t));
        }
        structured_mut.insert("block".into(), Value::Object(block));
    }
    let content_arr = result
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = content_arr.as_array_mut() {
        arr.push(serde_json::json!({"type": "text", "text": note}));
    }
}

pub(super) const MANIFEST_REFUSAL_NOTE: &str = "GOAT: this is outside what GOAT lets agents do with computer use on this host, not a missing macOS permission. Do not ask the person to change Privacy & Security for it. If the app opened after computer use started, ask for it with goat_computer_use_request; once it is available, observe it again before acting on it. Otherwise use another route or tell the person.";

/// Port of GOAT 1 `ComputerUseManifestRefusal.ts` (`DF-408`): when the driver refuses a call
/// outside GOAT's capability manifest with `permission_denied`, types it as
/// `refused: "targetRefused"`, `detail: "outside_manifest"` so agents never confuse it with a
/// missing macOS Privacy & Security grant.
pub fn type_manifest_refusal(envelope: &mut Value) {
    let Some(result) = envelope.get_mut("result").and_then(Value::as_object_mut) else {
        return;
    };
    if result.get("isError").and_then(Value::as_bool) != Some(true) {
        return;
    }
    let Some(structured) = result.get("structuredContent").and_then(Value::as_object) else {
        return;
    };
    if structured.contains_key("refused") {
        return;
    }
    let nested = structured.get("refusal").and_then(Value::as_object);
    let is_perm_denied = structured.get("code").and_then(Value::as_str)
        == Some("permission_denied")
        || nested.and_then(|r| r.get("code")).and_then(Value::as_str) == Some("permission_denied");
    if !is_perm_denied {
        return;
    }
    let mentions_manifest = result
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .filter_map(|item| item.get("text").and_then(Value::as_str))
        .chain(
            nested
                .and_then(|r| r.get("message"))
                .and_then(Value::as_str),
        )
        .chain(structured.get("message").and_then(Value::as_str))
        .any(|text| text.contains("capability manifest"));
    if !mentions_manifest {
        return;
    }
    if let Some(structured_mut) = result
        .get_mut("structuredContent")
        .and_then(Value::as_object_mut)
    {
        structured_mut.insert("refused".into(), Value::String("targetRefused".into()));
        structured_mut.insert("detail".into(), Value::String("outside_manifest".into()));
    }
    let content_arr = result
        .entry("content".to_owned())
        .or_insert_with(|| Value::Array(Vec::new()));
    if let Some(arr) = content_arr.as_array_mut() {
        arr.push(serde_json::json!({"type": "text", "text": MANIFEST_REFUSAL_NOTE}));
    }
}

/// A picture in a driver answer with the pixel size its header gives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SizedImage {
    pub mime_type: String,
    pub data_base64: String,
    pub width: u32,
    pub height: u32,
}

/// The pixel size a PNG or JPEG header gives; None for anything else or a header cut short.
pub fn image_size(bytes: &[u8]) -> Option<(u32, u32)> {
    if bytes.len() >= 24 && bytes.starts_with(&[0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A]) {
        let be = |at: usize| {
            u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]])
        };
        return Some((be(16), be(20)));
    }
    if bytes.starts_with(&[0xFF, 0xD8]) {
        let mut at = 2;
        while at + 4 <= bytes.len() {
            if bytes[at] != 0xFF {
                return None;
            }
            let marker = bytes[at + 1];
            if marker == 0xFF {
                at += 1;
                continue;
            }
            let length = usize::from(u16::from_be_bytes([bytes[at + 2], bytes[at + 3]]));
            let frame = (0xC0..=0xCF).contains(&marker) && ![0xC4, 0xC8, 0xCC].contains(&marker);
            if frame && at + 9 <= bytes.len() {
                let height = u16::from_be_bytes([bytes[at + 5], bytes[at + 6]]);
                let width = u16::from_be_bytes([bytes[at + 7], bytes[at + 8]]);
                return Some((u32::from(width), u32::from(height)));
            }
            at += 2 + length;
        }
    }
    None
}

/// A structured driver answer for the desktop engine: the envelope `{ status, result?: { content,
/// structuredContent?, isError }, error? }` read by `cua::driver_outcome` and
/// `cua::desktop::driver_replies`, and the answer's pictures with their pixel sizes. `status` is
/// `"settled"` for an answer, `"not_started"` when GOAT refused before sending (manifest,
/// arguments) and `"unknown_outcome"` when the call left and no usable answer came back by its
/// deadline.
#[derive(Debug, Clone)]
pub struct EnvelopeReply {
    pub envelope: Value,
    pub images: Vec<SizedImage>,
}

/// Host-enforced read-only boundary for `menu_bar_extras` (S1-12): GOAT 2 only ever allows
/// `operation: "system"` or `operation: "list"` and refuses mutating keys (`item`, `menu_item`,
/// `open_handle`) or operations (`open`, `click`, `close`).
pub fn is_menu_bar_extras_read_only(args: &Value) -> bool {
    let Some(map) = args.as_object() else {
        return false;
    };
    let op = map.get("operation").and_then(Value::as_str);
    if !matches!(op, Some("system" | "list")) {
        return false;
    }
    !["item", "menu_item", "open_handle"]
        .iter()
        .any(|forbidden| map.contains_key(*forbidden))
}

/// True when an `unknown_outcome` envelope came from an actual driver transport/process loss
/// rather than a single slow call timing out on a still-healthy live driver.
pub fn is_driver_connection_lost(envelope: &Value) -> bool {
    envelope.get("status").and_then(Value::as_str) == Some("unknown_outcome")
        && envelope
            .get("error")
            .and_then(|e| e.get("transportLost"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// True when an `unknown_outcome` envelope came from a driver call timing out before answering.
pub fn is_driver_call_timed_out(envelope: &Value) -> bool {
    envelope.get("status").and_then(Value::as_str) == Some("unknown_outcome")
        && envelope
            .get("error")
            .and_then(|e| e.get("timedOut"))
            .and_then(Value::as_bool)
            == Some(true)
}

/// The RPC allowlist and live control lease revocation must agree on OS denials.
pub(crate) fn is_input_permission_denied(code: &str) -> bool {
    matches!(
        code,
        "permission_denied"
            | "accessibility_permission_denied"
            | "accessibility_denied"
            | "automation_denied"
            | "automation_not_allowed"
            | "automation_pending"
            | "screen_recording_denied"
            | "input_monitoring_denied"
            | "computer_use_permission_missing"
    )
}

/// Preserve only known safety codes across the RPC boundary. A privacy refusal
/// must never mask a stop, a locked screen or a lost permission.
pub(crate) fn input_safety_code<'a>(
    codes: impl IntoIterator<Item = Option<&'a str>>,
) -> Option<&'a str> {
    codes
        .into_iter()
        .flatten()
        .filter_map(|code| {
            let priority = match code {
                "aborted_by_user" | "input_cancelled" | "emergency_stopped"
                | "stopped_by_person" => 4,
                "screen_locked" => 3,
                code if is_input_permission_denied(code) => 2,
                "secure_input_active"
                | "private_mode"
                | "password_field_protected"
                | "computer_denylist_refused"
                | "hard_denied_app" => 1,
                _ => return None,
            };
            Some((priority, code))
        })
        .max_by_key(|(priority, _)| *priority)
        .map(|(_, code)| code)
}
