//! Structured screen cell detail for `screen_cell` items and `screen_run` dynamic tools.
//!
//! Ports iOS `ThreadScreenCellParser` and `ThreadScreenCellSanitizer` (RN `screenCellPresentation.ts`).
//! Free text in [`ScreenCellDetail`] never carries secrets, JSON dumps, internal names or stack frames.

use serde_json::{Map, Value};
use url::Url;

use super::omitted_parsers::{bool_any, i32_opt_any, non_empty_str_any};
use super::tool_images::is_safe_attachment_id;

type JsonObject = Map<String, Value>;

const MAX_CELL_IMAGES: usize = 4;
const MAX_CELL_RECEIPTS: usize = 16;
const MAX_SCANNED_CHARS: usize = 4_096;
const MAX_URL_CHARS: usize = 2_048;
const MAX_HOST_CHARS: usize = 120;
const DEFAULT_IMAGE_WIDTH: u32 = 1_280;
const DEFAULT_IMAGE_HEIGHT: u32 = 800;

const INTERNAL_NAMES: [&str; 7] = [
    "screen_run",
    "screen_cell",
    "dynamic_tool",
    "cua-driver",
    "cua_driver",
    "turn_item",
    "tool_call",
];
const STRUCTURED_CONTENT: &str = "structuredcontent";

/// `_` stands for an optional `_` or `-` separator. `token` also covers every `*_auth_token` key.
const SECRET_KEYS: [&str; 7] = [
    "password",
    "passwd",
    "secret",
    "token",
    "api_key",
    "authorization",
    "typed_text",
];

/// Outcome of a screen cell.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenCellStatus {
    Running,
    Completed,
    Failed,
    Blocked,
    Cancelled,
}

/// What a screen cell acted on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ScreenCellTargetKind {
    Browser,
    Desktop,
    Site,
    App,
    Phone,
}

/// Attachment-backed screenshot of a screen cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCellImage {
    pub attachment_id: String,
    pub mime_type: String,
    pub width: u32,
    pub height: u32,
    pub byte_len: Option<u64>,
}

/// One step a screen cell reported.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCellReceipt {
    pub action: String,
    pub target: Option<String>,
    pub status: Option<String>,
    pub detail: Option<String>,
}

/// Display-ready facts of one screen cell.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenCellDetail {
    /// The item's own title, or a phrase for `action` when `uses_action_fallback_title` is set.
    pub title: String,
    pub uses_action_fallback_title: bool,
    pub target_label: Option<String>,
    pub target_kind: Option<ScreenCellTargetKind>,
    pub activity_label: Option<String>,
    pub action_count: Option<u32>,
    pub action: String,
    pub status: ScreenCellStatus,
    /// The cell's status token before normalization, for example `deadline`.
    pub reported_status: Option<String>,
    pub duration_ms: Option<u64>,
    pub duration_label: Option<String>,
    pub images: Vec<ScreenCellImage>,
    pub receipts: Vec<ScreenCellReceipt>,
    pub diagnostic_note: Option<String>,
    /// The engine token before labelling, for example `builtin`.
    pub engine: Option<String>,
    pub engine_label: Option<String>,
    pub engine_reason: Option<String>,
}

/// The JSON objects a cell's fields can live in. `body` and `item` are the same object for log lines.
struct CellSource<'a> {
    body: &'a JsonObject,
    item: &'a JsonObject,
    input: Option<&'a JsonObject>,
    output: Option<&'a JsonObject>,
    run: Option<&'a JsonObject>,
}

impl<'a> CellSource<'a> {
    fn new(
        body: &'a JsonObject,
        item: &'a JsonObject,
        input: Option<&'a JsonObject>,
        output: Option<&'a JsonObject>,
    ) -> Self {
        let run = object(output, "screenRun")
            .or_else(|| object(Some(body), "screenRun"))
            .or_else(|| object(Some(item), "screenRun"))
            .or_else(|| object(output_meta(body, item), "screenRun"));
        Self {
            body,
            item,
            input,
            output,
            run,
        }
    }

    fn item_text(&self, key: &str) -> Option<&'a str> {
        text(Some(self.body), key).or_else(|| text(Some(self.item), key))
    }

    fn array(&self, objects: &[(Option<&'a JsonObject>, &str)]) -> &'a [Value] {
        objects
            .iter()
            .filter_map(|(obj, key)| obj.and_then(|o| o.get(*key)).and_then(Value::as_array))
            .find(|list| !list.is_empty())
            .map_or(&[], Vec::as_slice)
    }
}

/// Parses a `screen_cell` turn item.
pub(crate) fn parse_screen_cell_item(body: &JsonObject, item: &JsonObject) -> ScreenCellDetail {
    build_detail(&CellSource::new(
        body,
        item,
        object(Some(body), "input").or(Some(body)),
        object(Some(body), "output").or(Some(body)),
    ))
}

/// Parses a `screen_run` dynamic tool, or returns `None` when the item is another tool.
/// `known_screen_cell` skips that check for a row the caller already shows as a screen cell.
pub(crate) fn parse_dynamic_tool_screen_cell(
    body: &JsonObject,
    item: &JsonObject,
    known_screen_cell: bool,
) -> Option<ScreenCellDetail> {
    const NAME_KEYS: [&str; 3] = ["toolName", "tool_name", "name"];
    let raw_input = object(Some(body), "input").or_else(|| object(Some(item), "input"));
    let input = object(raw_input, "arguments").or(raw_input);
    let raw_output = object(Some(body), "output").or_else(|| object(Some(item), "output"));
    let output = object(raw_output, "structuredContent").or(raw_output);
    let source = CellSource::new(body, item, input, output);

    if !known_screen_cell {
        let name = non_empty_str_any(body, &NAME_KEYS)
            .or_else(|| non_empty_str_any(item, &NAME_KEYS))?
            .to_ascii_lowercase();
        let is_screen_run = name == "screen_run"
            || name.ends_with("_screen_run")
            || name.ends_with(".screen_run")
            || name.ends_with("screen.run");
        // Only the bare name is unambiguous. Prefixed names need a screen cell field as well.
        let has_cell_field = name == "screen_run"
            || source.run.is_some()
            || text(output, "cellStatus").is_some()
            || output.is_some_and(|o| o.get("images").is_some_and(Value::is_array))
            || text(input, "action").is_some()
            || text(input, "kind") == Some("screen_cell")
            || text(output, "kind") == Some("screen_cell");
        if !is_screen_run || !has_cell_field {
            return None;
        }
    }
    Some(build_detail(&source))
}

fn build_detail(source: &CellSource<'_>) -> ScreenCellDetail {
    let CellSource {
        input, output, run, ..
    } = *source;
    let action = text(input, "action")
        .or_else(|| text(run, "action"))
        .or_else(|| source.item_text("action"))
        .and_then(|raw| sanitize_text(raw, 40, false))
        .map_or_else(|| "run".to_owned(), |a| a.to_ascii_lowercase());
    let custom_title = [
        source.item_text("title"),
        text(input, "title"),
        text(run, "title"),
        text(output, "title"),
    ]
    .into_iter()
    .flatten()
    .find_map(|raw| sanitize_text(raw, 120, false));
    let raw_status = text(run, "status")
        .or_else(|| text(output, "cellStatus"))
        .or_else(|| source.item_text("cellStatus"))
        .or_else(|| source.item_text("cell_status"))
        .map(|s| s.trim().to_ascii_lowercase());
    let status = normalize_status(raw_status.as_deref())
        .unwrap_or_else(|| lifecycle_status(source.body, source.item));
    let running = status == ScreenCellStatus::Running;

    let engine_choice = object(Some(source.body), "engineChoice")
        .or_else(|| object(Some(source.item), "engineChoice"))
        .or_else(|| object(output, "engineChoice"));
    let engine = text(engine_choice, "engine")
        .or_else(|| source.item_text("engine"))
        .or_else(|| text(output, "engine"));
    let (target_label, target_kind) = extract_target(source);

    let calls = source.array(&[(run, "calls"), (output, "calls")]);
    let activity_label = calls
        .iter()
        .rev()
        .filter_map(|call| text(call.as_object(), "method"))
        .find_map(|method| activity_verb(method, target_kind, running))
        .or_else(|| activity_verb(&action, target_kind, running));
    let duration_ms = [run, output, Some(source.body), Some(source.item)]
        .into_iter()
        .find_map(|obj| positive_integer(obj, "durationMs"));
    let action_count = positive_integer(run, "actionCount")
        .or_else(|| positive_integer(output, "actionCount"))
        .or_else(|| u64::try_from(calls.len()).ok().filter(|&n| n > 0))
        .map(saturating_u32);

    ScreenCellDetail {
        uses_action_fallback_title: custom_title.is_none(),
        title: custom_title.unwrap_or_else(|| fallback_title(&action).to_owned()),
        target_label,
        target_kind,
        activity_label: activity_label.map(ToOwned::to_owned),
        action_count,
        action,
        status,
        diagnostic_note: diagnostic_note(status, raw_status.as_deref(), source),
        reported_status: raw_status.and_then(|s| sanitize_text(&s, 40, false)),
        duration_ms,
        duration_label: duration_ms.map(format_duration),
        images: extract_images(source),
        receipts: extract_receipts(source),
        engine: engine
            .and_then(|e| sanitize_text(e, 40, false))
            .map(|e| e.to_ascii_lowercase()),
        engine_label: engine.and_then(engine_display).map(|(l, _)| l.to_owned()),
        engine_reason: text(engine_choice, "reason").and_then(|r| sanitize_text(r, 160, false)),
    }
}

fn object<'a>(obj: Option<&'a JsonObject>, key: &str) -> Option<&'a JsonObject> {
    obj.and_then(|o| o.get(key)).and_then(Value::as_object)
}

fn text<'a>(obj: Option<&'a JsonObject>, key: &str) -> Option<&'a str> {
    obj.and_then(|o| non_empty_str_any(o, &[key]))
}

fn output_meta<'a>(body: &'a JsonObject, item: &'a JsonObject) -> Option<&'a JsonObject> {
    ["outputMeta", "output_meta"]
        .into_iter()
        .find_map(|key| object(Some(body), key).or_else(|| object(Some(item), key)))
}

fn positive_integer(obj: Option<&JsonObject>, key: &str) -> Option<u64> {
    let value = obj?.get(key)?;
    value
        .as_u64()
        .or_else(|| {
            // A float cast saturates, and the filter drops negative and non-finite input.
            value
                .as_f64()
                .filter(|f| f.is_finite() && *f > 0.0)
                .map(|f| f.round() as u64)
        })
        .filter(|&n| n > 0)
}

fn saturating_u32(value: u64) -> u32 {
    u32::try_from(value).unwrap_or(u32::MAX)
}

fn fallback_title(action: &str) -> &'static str {
    match action {
        "open" => "Open page",
        "observe" | "inspect" => "Inspect page",
        "input" => "Interact with page",
        "launch" => "Launch app",
        "click" => "Click",
        "type" => "Type",
        "navigate" => "Navigate",
        "capture" => "Capture screen",
        "scroll" => "Scroll",
        _ => "Run browser step",
    }
}

fn normalize_status(raw: Option<&str>) -> Option<ScreenCellStatus> {
    Some(match raw? {
        "completed" | "succeeded" | "ok" => ScreenCellStatus::Completed,
        "running" | "in_progress" | "pending" => ScreenCellStatus::Running,
        "failed" | "error" | "deadline" | "timeout" | "resource_exhausted" => {
            ScreenCellStatus::Failed
        }
        "blocked" | "denied" | "refused" | "permission_denied" => ScreenCellStatus::Blocked,
        "stopped" | "cancelled" | "canceled" | "aborted" => ScreenCellStatus::Cancelled,
        _ => return None,
    })
}

/// State of a cell that reported no status of its own (iOS `projectedLifecycle`). A tool can finish
/// with item status `completed` and still carry an error flag or a failing exit code.
fn lifecycle_status(body: &JsonObject, item: &JsonObject) -> ScreenCellStatus {
    const ERROR_KEYS: [&str; 2] = ["isError", "is_error"];
    const EXIT_KEYS: [&str; 2] = ["exitCode", "exit_code"];
    let is_error = bool_any(body, &ERROR_KEYS)
        || bool_any(item, &ERROR_KEYS)
        || output_meta(body, item).is_some_and(|meta| bool_any(meta, &ERROR_KEYS));
    let exit_code = i32_opt_any(body, &EXIT_KEYS).or_else(|| i32_opt_any(item, &EXIT_KEYS));
    if is_error || exit_code.is_some_and(|code| code != 0) {
        return ScreenCellStatus::Failed;
    }
    let status = non_empty_str_any(body, &["status"])
        .or_else(|| non_empty_str_any(item, &["status"]))
        .unwrap_or("")
        .to_ascii_lowercase();
    match status.as_str() {
        "failed" | "error" => ScreenCellStatus::Failed,
        "in_progress" | "inprogress" | "running" | "pending" | "waiting" => {
            ScreenCellStatus::Running
        }
        "declined" => ScreenCellStatus::Blocked,
        "stopped" | "cancelled" | "canceled" | "interrupted" => ScreenCellStatus::Cancelled,
        _ => ScreenCellStatus::Completed,
    }
}

fn engine_display(raw: &str) -> Option<(&'static str, ScreenCellTargetKind)> {
    Some(match raw.trim().to_ascii_lowercase().as_str() {
        "aside" | "ego" | "builtin" | "browser" | "chromium" => {
            ("Browser", ScreenCellTargetKind::Browser)
        }
        "desktop" | "native" | "os" => ("Desktop", ScreenCellTargetKind::Desktop),
        "safari" => ("Safari", ScreenCellTargetKind::App),
        "chrome" => ("Chrome", ScreenCellTargetKind::App),
        "firefox" => ("Firefox", ScreenCellTargetKind::App),
        "arc" => ("Arc", ScreenCellTargetKind::App),
        _ => return None,
    })
}

fn extract_target(source: &CellSource<'_>) -> (Option<String>, Option<ScreenCellTargetKind>) {
    let CellSource {
        input, output, run, ..
    } = *source;
    for target in source.array(&[(run, "targets")]).iter().rev() {
        let target = target.as_object();
        if let Some(label) = text(target, "label").and_then(|l| sanitize_text(l, 60, false)) {
            let kind = match text(target, "kind")
                .unwrap_or("")
                .to_ascii_lowercase()
                .as_str()
            {
                "phone" => ScreenCellTargetKind::Phone,
                "app" => ScreenCellTargetKind::App,
                _ => ScreenCellTargetKind::Site,
            };
            return (Some(label), Some(kind));
        }
    }
    let host = ["url", "siteOrigin"]
        .into_iter()
        .flat_map(|key| [text(output, key), text(input, key)])
        .flatten()
        .find_map(safe_hostname);
    if host.is_some() {
        return (host, Some(ScreenCellTargetKind::Site));
    }
    let app = ["appName", "app", "targetLabel"]
        .into_iter()
        .flat_map(|key| [text(output, key), text(input, key)])
        .flatten()
        .find_map(|raw| sanitize_text(raw, 60, false));
    if app.is_some() {
        return (app, Some(ScreenCellTargetKind::App));
    }
    [
        source.item_text("engine"),
        text(input, "engine"),
        text(output, "engine"),
    ]
    .into_iter()
    .flatten()
    .find_map(engine_display)
    .map_or((None, None), |(label, kind)| {
        (Some(label.to_owned()), Some(kind))
    })
}

fn activity_verb(
    token: &str,
    target_kind: Option<ScreenCellTargetKind>,
    running: bool,
) -> Option<&'static str> {
    let is_browser = matches!(
        target_kind,
        Some(ScreenCellTargetKind::Site | ScreenCellTargetKind::Browser)
    );
    let (now, done) = match token.trim().to_ascii_lowercase().as_str() {
        "open_tab" | "navigate_tab" | "navigate" | "open" => ("Navigating", "Navigated"),
        "read_page" | "tab_status" => ("Reading", "Read"),
        "click" | "right_click" | "hover" | "drag" => ("Clicking", "Clicked"),
        "type_text" | "type" | "phone_type" => ("Typing", "Typed"),
        "scroll" => ("Scrolling", "Scrolled"),
        "launch_app" | "launch" | "phone_open_app" => ("Opening app", "Opened app"),
        "phone_tap" | "tap" => ("Tapping", "Tapped"),
        "phone_swipe" | "swipe" => ("Swiping", "Swiped"),
        "observe" | "screenshot" | "phone_observe" | "phone_describe" if is_browser => {
            ("Reading", "Read")
        }
        "observe" | "screenshot" | "phone_observe" | "phone_describe" => ("Observing", "Observed"),
        _ => return None,
    };
    Some(if running { now } else { done })
}

fn format_duration(ms: u64) -> String {
    if ms < 1_000 {
        return format!("{ms} ms");
    }
    if ms < 60_000 {
        return format!("{:.1} s", ms as f64 / 1_000.0);
    }
    let total_secs = ms.saturating_add(500) / 1_000;
    let (mins, secs) = (total_secs / 60, total_secs % 60);
    if secs > 0 {
        format!("{mins}m {secs}s")
    } else {
        format!("{mins}m")
    }
}

fn extract_images(source: &CellSource<'_>) -> Vec<ScreenCellImage> {
    let mut images: Vec<ScreenCellImage> = Vec::new();
    let raw = source.array(&[
        (source.output, "images"),
        (Some(source.body), "images"),
        (Some(source.item), "images"),
    ]);
    for entry in raw.iter().filter_map(Value::as_object) {
        if images.len() >= MAX_CELL_IMAGES {
            break;
        }
        let Some(id) = non_empty_str_any(entry, &["attachmentId", "attachment_id"])
            .filter(|id| is_safe_attachment_id(id))
        else {
            continue;
        };
        if images.iter().any(|img| img.attachment_id == id) {
            continue;
        }
        let mime = non_empty_str_any(entry, &["mimeType", "mime_type"])
            .unwrap_or("")
            .to_ascii_lowercase();
        let side =
            |key, default| positive_integer(Some(entry), key).map_or(default, saturating_u32);
        images.push(ScreenCellImage {
            attachment_id: id.to_owned(),
            mime_type: if matches!(mime.as_str(), "image/jpeg" | "image/jpg") {
                "image/jpeg"
            } else {
                "image/png"
            }
            .to_owned(),
            width: side("width", DEFAULT_IMAGE_WIDTH),
            height: side("height", DEFAULT_IMAGE_HEIGHT),
            byte_len: positive_integer(Some(entry), "byteLen"),
        });
    }
    images
}

fn extract_receipts(source: &CellSource<'_>) -> Vec<ScreenCellReceipt> {
    let raw = source.array(&[
        (source.output, "receipts"),
        (source.run, "receipts"),
        (Some(source.body), "receipts"),
        (Some(source.item), "receipts"),
        (source.run, "calls"),
        (source.output, "calls"),
    ]);
    raw.iter()
        .take(MAX_CELL_RECEIPTS)
        .filter_map(|entry| {
            let Some(obj) = entry.as_object() else {
                return Some(ScreenCellReceipt {
                    action: sanitize_text(entry.as_str()?, 64, false)?,
                    target: None,
                    status: None,
                    detail: None,
                });
            };
            let clean = |keys: &[&str], max| {
                non_empty_str_any(obj, keys).and_then(|raw| sanitize_text(raw, max, false))
            };
            let target = text(object(Some(obj), "subject"), "label")
                .and_then(|raw| sanitize_text(raw, 80, false))
                .or_else(|| clean(&["target", "surface"], 80));
            Some(ScreenCellReceipt {
                action: clean(&["method", "action", "op"], 64).or_else(|| target.clone())?,
                target,
                status: clean(&["verdict", "status", "outcome"], 32),
                detail: clean(&["summary", "error", "message"], 120),
            })
        })
        .collect()
}

fn diagnostic_note(
    status: ScreenCellStatus,
    raw_status: Option<&str>,
    source: &CellSource<'_>,
) -> Option<String> {
    let fallback = match (raw_status, status) {
        (Some("deadline" | "timeout"), _) => "Step timed out before finishing.",
        (Some("resource_exhausted"), _) => "Step reached its resource limit.",
        (_, ScreenCellStatus::Blocked) => "Step was blocked by permissions or focus.",
        (_, ScreenCellStatus::Failed) => "Step could not be completed.",
        (_, ScreenCellStatus::Cancelled) => "Step was cancelled.",
        (_, ScreenCellStatus::Running | ScreenCellStatus::Completed) => return None,
    };
    let output = source.output;
    let error = object(output, "error")
        .or_else(|| object(Some(source.body), "error"))
        .or_else(|| object(Some(source.item), "error"));
    [
        text(output, "error"),
        text(error, "message"),
        source.item_text("error"),
        text(output, "reason"),
        text(output, "diagnostic"),
        text(output, "failureMessage"),
        text(output, "message"),
    ]
    .into_iter()
    .flatten()
    .find_map(|raw| sanitize_text(raw, 160, true))
    .or_else(|| Some(fallback.to_owned()))
}

/// Host of an http(s) URL without credentials or secret-looking parts.
pub(crate) fn safe_hostname(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.chars().count() > MAX_URL_CHARS || has_secret_value(trimmed) {
        return None;
    }
    let url = Url::parse(trimmed).ok()?;
    if !matches!(url.scheme(), "http" | "https")
        || !url.username().is_empty()
        || url.password().is_some()
    {
        return None;
    }
    url.host_str()
        .filter(|host| !host.is_empty() && host.chars().count() <= MAX_HOST_CHARS)
        .map(ToOwned::to_owned)
}

/// First line of `raw` as one clean line of at most `max_chars`, or `None` when it is unsafe to show.
pub(crate) fn sanitize_text(
    raw: &str,
    max_chars: usize,
    strip_stack_frame: bool,
) -> Option<String> {
    let line = raw.split(['\n', '\r']).next().unwrap_or("");
    // Checked before the cut below, which would drop a dump's closing bracket.
    let is_blank = |c: char| c.is_whitespace() || c.is_control() || is_invisible(c);
    if looks_like_json_dump(line.trim_matches(is_blank)) {
        return None;
    }
    // Only a short prefix is ever shown, so a huge line does not need a full scan.
    let line = line
        .char_indices()
        .nth(MAX_SCANNED_CHARS)
        .map_or(line, |(end, _)| &line[..end]);
    let line = if strip_stack_frame {
        remove_stack_frame(line)
    } else {
        line
    };
    let cleaned = line
        .replace(is_invisible, "")
        .replace(char::is_control, " ")
        .replace('\u{2014}', " - ")
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    if cleaned.is_empty() || looks_like_json_dump(&cleaned) || has_secret_value(&cleaned) {
        return None;
    }
    let lower = cleaned.to_ascii_lowercase();
    if lower.contains(STRUCTURED_CONTENT) || INTERNAL_NAMES.iter().any(|name| lower.contains(name))
    {
        return None;
    }
    if cleaned.chars().count() <= max_chars {
        return Some(cleaned);
    }
    let kept: String = cleaned.chars().take(max_chars.saturating_sub(1)).collect();
    Some(format!("{}…", kept.trim_end()))
}

/// Characters that take no space and could split a word the filters look for.
fn is_invisible(c: char) -> bool {
    matches!(
        c,
        '\u{ad}'
            | '\u{200b}'..='\u{200f}'
            | '\u{202a}'..='\u{202e}'
            | '\u{2060}'..='\u{2069}'
            | '\u{feff}'
    )
}

fn looks_like_json_dump(text: &str) -> bool {
    let wrapped = |open, close| text.starts_with(open) && text.ends_with(close);
    if wrapped('{', '}') || wrapped('[', ']') {
        return true;
    }
    // A dump cut off before its closing brace still starts with `{"key":`.
    text.strip_prefix('{')
        .and_then(|rest| rest.trim_start().strip_prefix('"'))
        .and_then(|rest| rest.split_once('"'))
        .is_some_and(|(key, rest)| !key.is_empty() && rest.trim_start().starts_with(':'))
}

/// Cuts a trailing ` at fn (…)`, ` at /path` or ` at C:\path` stack frame.
fn remove_stack_frame(text: &str) -> &str {
    let mut previous_is_space = false;
    for (idx, ch) in text.char_indices() {
        let run_start = ch.is_whitespace() && !previous_is_space;
        previous_is_space = ch.is_whitespace();
        if !run_start {
            continue;
        }
        let Some(after_at) = text[idx..].trim_start().strip_prefix("at") else {
            continue;
        };
        let frame = after_at.trim_start();
        if frame.len() < after_at.len() && is_stack_frame(frame) {
            return &text[..idx];
        }
    }
    text
}

fn is_stack_frame(frame: &str) -> bool {
    let bytes = frame.as_bytes();
    if bytes.first() == Some(&b'/')
        || (bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1..3] == *b":\\")
    {
        return true;
    }
    let name_len = frame
        .find(|c: char| !(c.is_ascii_alphanumeric() || matches!(c, '_' | '$' | '.' | '<' | '>')))
        .unwrap_or(frame.len());
    let rest = &frame[name_len..];
    name_len > 0 && rest.starts_with(char::is_whitespace) && rest.trim_start().starts_with('(')
}

/// Whether `text` holds something shaped like a credential (RN `hasSecretValue`).
pub(crate) fn has_secret_value(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    let bytes = lower.as_bytes();
    let is_word = |b: u8| b.is_ascii_alphanumeric() || b == b'_';
    (0..bytes.len()).any(|at| {
        let rest = &bytes[at..];
        if is_keyed_secret(rest) || is_bearer_token(rest) {
            return true;
        }
        let at_boundary = at == 0 || !is_word(bytes[at - 1]);
        at_boundary && is_known_token(rest)
    })
}

/// `password: x`, `api-key=x` and the like. A quote may close the key.
fn is_keyed_secret(rest: &[u8]) -> bool {
    SECRET_KEYS.iter().any(|key| {
        let mut at = 0;
        for expected in key.bytes() {
            if expected == b'_' {
                at += usize::from(matches!(rest.get(at), Some(b'_' | b'-')));
            } else if rest.get(at) == Some(&expected) {
                at += 1;
            } else {
                return false;
            }
        }
        at += usize::from(matches!(rest.get(at), Some(b'"' | b'\'')));
        at += run_len(&rest[at..], |b| b.is_ascii_whitespace());
        if !matches!(rest.get(at), Some(b':' | b'=')) {
            return false;
        }
        at += 1;
        at += run_len(&rest[at..], |b| b.is_ascii_whitespace());
        at < rest.len()
    })
}

fn is_bearer_token(rest: &[u8]) -> bool {
    let Some(after) = rest.strip_prefix(b"bearer") else {
        return false;
    };
    let gap = run_len(after, |b| b.is_ascii_whitespace());
    gap > 0
        && run_len(&after[gap..], |b| {
            b.is_ascii_alphanumeric() || b"._~+/=-".contains(&b)
        }) >= 8
}

/// OpenAI, GitHub, Slack and AWS key prefixes, and JWTs.
fn is_known_token(rest: &[u8]) -> bool {
    let alnum = |b: u8| b.is_ascii_alphanumeric();
    let alnum_dash = |b: u8| b.is_ascii_alphanumeric() || b == b'-';
    let word_dash = |b: u8| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-');
    if let Some(body) = rest.strip_prefix(b"sk-") {
        return run_len(body, word_dash) >= 10;
    }
    if let Some(body) = rest.strip_prefix(b"ghp_") {
        return run_len(body, alnum) >= 10;
    }
    if let Some(body) = rest.strip_prefix(b"akia") {
        return run_len(body, alnum) >= 12;
    }
    if let Some([kind, b'-', body @ ..]) = rest.strip_prefix(b"xox") {
        return b"baprs".contains(kind) && run_len(body, alnum_dash) >= 10;
    }
    if let Some(body) = rest.strip_prefix(b"eyj") {
        let header = run_len(body, word_dash);
        return header >= 12
            && body.get(header) == Some(&b'.')
            && run_len(&body[header + 1..], word_dash) >= 8;
    }
    false
}

fn run_len(bytes: &[u8], in_run: impl Fn(u8) -> bool) -> usize {
    bytes
        .iter()
        .position(|&b| !in_run(b))
        .unwrap_or(bytes.len())
}
