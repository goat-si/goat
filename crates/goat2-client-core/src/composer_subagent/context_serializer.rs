// Parity-Pair: packages/goat2-client/src/composerContext.ts
//! R-20D (Part 3): Canonical `ComposerContextRecord` wire serializer & `<goat_context version="1">`
//! capability/context envelope expander, display extractor, and draft collapser.
//!
//! Matches Desktop (`apps/web/src/composer/composerCapabilityContext.ts`,
//! `packages/shared/src/composerContextReferences.ts`, `packages/goat2-client/src/composerContext.ts`)
//! and RN (`packages/client-runtime/src/goat2/commandMethod.ts:415-586`) as well as the Rust host
//! contract (`crates/goat2-contracts/src/context.rs`).

use std::collections::{HashMap, HashSet};

use super::context_envelope::{
    replace_draft_and_context_capabilities, replace_outside_code,
    scan_inline_context_refs_in_segment,
};
use super::context_links::{
    ComposerLinkTarget, LinkResolution, ThreadRef, encode_link_part, resolve_link,
};

use goat2_contracts::context::{
    ComposerContextRecord as WireContextRecord, MAX_COMPOSER_CONTEXT_RECORDS,
    MAX_CONTEXT_FIELD_CHARS, MAX_CONTEXT_ID_CHARS, MAX_CONTEXT_LABEL_CHARS,
};
use goat2_contracts::machine::MachineRef;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub(super) const CONTEXT_ENVELOPE_OPEN: &str = "<goat_context version=\"1\">";
pub(super) const CONTEXT_ENVELOPE_CLOSE: &str = "</goat_context>";

const WEB_PAGE_ROUTING: &str = "Web pages, even in a browser the user names such as Chrome, go through GOAT's browser: screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. screen.app() is for native apps and a browser's own dialogs, never for page content.";

const PHONE_CAPABILITY_CONTEXT_ENTRY: &str = "<context kind=\"capability\" id=\"capability_phone\">\ncapability: phone\nUse GOAT's Phone Use tools (device.list/device.open and screen.phone() in goat_screen_run) to see and operate a connected phone, iOS Simulator, or Android emulator for this turn.\n</context>";

const BROWSER_CAPABILITY_CONTEXT_ENTRY: &str = "<context kind=\"capability\" id=\"capability_browser\">\ncapability: browser\nThe user asked you to use GOAT's built-in browser for this turn: open, read and operate web pages in it so the user can watch the page in the preview.\nWeb pages, even in a browser the user names such as Chrome, go through GOAT's browser: screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. screen.app() is for native apps and a browser's own dialogs, never for page content.\nIf the preview tools are not in your tool list, tell the user the built-in browser is unavailable for this turn instead of using another browser.\n</context>";

const COMPUTER_USE_CAPABILITY_CONTEXT_ENTRY: &str = "<context kind=\"capability\" id=\"capability_computer-use\">\ncapability: computer-use\nThe user asked you to use computer use for this turn: see and operate apps on this computer with the computer use tools, following the computer use guidance in your instructions.\nWeb pages, even in a browser the user names such as Chrome, go through GOAT's browser: screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. screen.app() is for native apps and a browser's own dialogs, never for page content.\nIf those tools are not in your tool list, do not work around it with scripts or other input tools. Tell the user computer use is unavailable for this turn and that they can set it up in Settings > Computer, or ask for admission with computer_use.request when this thread runs unattended.\n</context>";

/// Turn capability requested via `@Browser`, `@Computer`, or `@Phone`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerCapabilityKind {
    Browser,
    ComputerUse,
    Phone,
}

impl ComposerCapabilityKind {
    pub fn context_id(self) -> &'static str {
        match self {
            Self::Browser => "capability_browser",
            Self::ComputerUse => "capability_computer-use",
            Self::Phone => "capability_phone",
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            Self::Browser => "Browser",
            Self::ComputerUse => "Computer",
            Self::Phone => "Phone",
        }
    }

    pub fn draft_markdown(self) -> &'static str {
        match self {
            Self::Browser => "[@Browser](capability:browser)",
            Self::ComputerUse => "[@Computer](capability:computer-use)",
            Self::Phone => "[@Phone](capability:phone)",
        }
    }

    pub fn display_markdown(self) -> &'static str {
        match self {
            Self::Browser => "[Browser](goat-context://v1/capability/capability_browser)",
            Self::ComputerUse => "[Computer](goat-context://v1/capability/capability_computer-use)",
            Self::Phone => "[Phone](goat-context://v1/phone-capability/capability_phone)",
        }
    }

    pub fn provider_marker(self) -> &'static str {
        match self {
            Self::Browser => "[Capability: Browser; ref=capability_browser]",
            Self::ComputerUse => "[Capability: Computer; ref=capability_computer-use]",
            Self::Phone => "[Capability: Phone; ref=capability_phone]",
        }
    }

    pub fn xml_entry(self) -> &'static str {
        match self {
            Self::Browser => BROWSER_CAPABILITY_CONTEXT_ENTRY,
            Self::ComputerUse => COMPUTER_USE_CAPABILITY_CONTEXT_ENTRY,
            Self::Phone => PHONE_CAPABILITY_CONTEXT_ENTRY,
        }
    }

    pub fn from_context_id(id: &str) -> Option<Self> {
        match id {
            "capability_browser" => Some(Self::Browser),
            "capability_computer-use" => Some(Self::ComputerUse),
            "capability_phone" => Some(Self::Phone),
            _ => None,
        }
    }
}

/// Returns the canonical `goat-context://v1/...` URI for a capability
/// (fixing Phone to `goat-context://v1/phone-capability/capability_phone`).
pub fn canonical_capability_uri(capability: ComposerCapabilityKind) -> &'static str {
    match capability {
        ComposerCapabilityKind::Browser => "goat-context://v1/capability/capability_browser",
        ComposerCapabilityKind::ComputerUse => {
            "goat-context://v1/capability/capability_computer-use"
        }
        ComposerCapabilityKind::Phone => "goat-context://v1/phone-capability/capability_phone",
    }
}

/// Send RPC path determining which `ComposerContextRecord` kinds are legal on the wire.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerSendPath {
    SendInput,
    StartThread,
    CreateSideChat,
    GoatBotSend,
    RewindBranch,
}

/// Kind of structured context record held in a composer draft.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerContextRecordKind {
    Tab,
    App,
    Window,
    Thread,
    Bot,
}

/// Flat client-side context record passed into [`prepare_composer_message_for_send`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerContextRecordInput {
    pub kind: ComposerContextRecordKind,
    /// Draft `contextId` or `mentionId` referenced by `[label](goat-context://v1/...)`.
    pub mention_id: String,
    /// Primary target identifier (`tabId`, `appBundleId`, `windowId`, `threadId`, or `botId`).
    pub primary_id: String,
    /// Secondary identifier (`appBundleId` for `Window`, `environmentId` for `Tab`).
    pub secondary_id: Option<String>,
    /// Display title or name (`title`, `name`, or `windowTitle`).
    pub label: Option<String>,
    /// Secondary display name (`appName` for `Window`).
    pub secondary_label: Option<String>,
    /// URL (`url` for `Tab`).
    pub url: Option<String>,
    /// Browser instance id (`browserInstanceId` for `Tab`).
    pub browser_instance_id: Option<String>,
    /// Remote origin machine node id (`machine.nodeId` for remote `Thread`).
    pub machine_node_id: Option<String>,
    /// Remote origin machine display name (`machine.name` for remote `Thread`).
    pub machine_name: Option<String>,
    /// The bot whose own chat this `Thread` is, when it was picked as a bot. Display identity only.
    #[serde(default)]
    pub bot_id: Option<String>,
    /// That bot's name when it was picked.
    #[serde(default)]
    pub bot_name: Option<String>,
    /// When true, keep this record even if no inline `goat-context://` chip references its
    /// `mention_id` in `text` (e.g. pill-only `"To <bot>"` chip or detached attachment pill).
    pub always_attach: bool,
}

/// Serialization options for [`prepare_composer_message_for_send`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerSendSerializeOptions {
    /// When false (e.g. remote relayed `start_thread` where host drops `contextRecords`),
    /// all records fall back into inline `<goat_context version="1">` XML so nothing is lost.
    pub structured_records: bool,
    /// When true, `goat-thread://` links stay in the text as written, next to their records (new-task and bot sends).
    pub keep_thread_links: bool,
    /// The machine the message goes to. A thread on it is local there, so its record names no machine.
    pub target_environment_id: Option<String>,
}

impl Default for ComposerSendSerializeOptions {
    fn default() -> Self {
        Self {
            structured_records: true,
            keep_thread_links: false,
            target_environment_id: None,
        }
    }
}

/// Validation / serialization error for composer context records.
#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ComposerContextError {
    #[error("too many context records ({count} exceeds maximum {max})")]
    TooManyRecords { count: usize, max: usize },
    #[error("multiple bot target records in one message (at most one allowed)")]
    MultipleBotTargets,
    #[error("invalid context record `{field}`: {reason}")]
    InvalidField { field: String, reason: String },
}

/// Wire-ready output of [`prepare_composer_message_for_send`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PreparedComposerMessage {
    /// Final text with readable references and optional trailing `<goat_context version="1">` block.
    pub text: String,
    /// Canonical wire `ComposerContextRecord` JSON array (empty JSON `"[]"` when none).
    pub context_records_json: String,
    /// Number of validated wire `contextRecords` emitted.
    pub context_record_count: u32,
    /// Capabilities detected and serialized into `<goat_context version="1">`.
    pub capabilities: Vec<ComposerCapabilityKind>,
    /// True when at least one wire `Thread` record targets a remote machine (`machine` set).
    pub has_remote_thread_context: bool,
    /// Deduplicated human-readable remote machine names referenced by remote `@thread` records.
    pub remote_thread_machine_names: Vec<String>,
    /// Routed `@bot` target ID when present on a bot-chat send.
    pub bot_target_id: Option<String>,
    /// Count of orphaned/disallowed draft records cleanly stripped before send.
    pub stripped_record_count: u32,
}

/// Result of extracting recognized `<goat_context version="1">` capability entries for display.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ExtractedGoatContext {
    pub text: String,
    pub capabilities: Vec<ComposerCapabilityKind>,
}

// ============================================================================
// Sanitization & Reference Parsing Helpers
// ============================================================================

fn strip_control_chars(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

fn truncate_code_points(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    value.chars().take(max_chars).collect()
}

fn sanitize_context_label(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let replaced: String = raw
        .chars()
        .map(|c| {
            if matches!(c, '\r' | '\n' | '\t') {
                ' '
            } else {
                c
            }
        })
        .collect();
    let stripped = strip_control_chars(&replaced);
    let collapsed = stripped.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        None
    } else {
        Some(truncate_code_points(&collapsed, MAX_CONTEXT_LABEL_CHARS))
    }
}

fn sanitize_context_field(raw: Option<&str>) -> Option<String> {
    let raw = raw?;
    let cleaned = strip_control_chars(raw).trim().to_owned();
    if cleaned.is_empty() || cleaned.chars().count() > MAX_CONTEXT_FIELD_CHARS {
        return None;
    }
    Some(cleaned)
}

fn to_valid_mention_id(raw: &str, used: &mut HashSet<String>, index: usize) -> String {
    let mut base: String = raw
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '_' || c == '-' {
                c
            } else {
                '_'
            }
        })
        .take(MAX_CONTEXT_ID_CHARS)
        .collect();
    if base.is_empty() {
        base = format!("ctx_{}", index + 1);
    }
    let mut candidate = base.clone();
    let mut suffix = 2usize;
    while used.contains(&candidate) {
        let tail = format!("_{suffix}");
        suffix += 1;
        let prefix_len = MAX_CONTEXT_ID_CHARS.saturating_sub(tail.len());
        candidate = format!("{}{}", &base[..base.len().min(prefix_len)], tail);
    }
    used.insert(candidate.clone());
    candidate
}

fn escape_readable_markdown_label(label: &str) -> String {
    let collapsed = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    for ch in collapsed.chars() {
        match ch {
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '\\' => out.push_str("\\\\"),
            _ => out.push(ch),
        }
    }
    out
}

fn escape_xml_payload_tags(text: &str) -> String {
    let lower = text.to_ascii_lowercase();
    let mut out = String::with_capacity(text.len());
    let mut i = 0usize;
    let bytes = text.as_bytes();
    while i < bytes.len() {
        if bytes[i] == b'<' {
            let rest = &lower[i + 1..];
            let after_slash = rest.strip_prefix('/').unwrap_or(rest);
            let is_reserved = ["goat_context", "t3_context", "context"].iter().any(|tag| {
                after_slash.strip_prefix(tag).is_some_and(|after| {
                    after
                        .bytes()
                        .next()
                        .is_none_or(|b| !b.is_ascii_alphanumeric() && b != b'_')
                })
            });
            if is_reserved {
                out.push_str("&lt;");
                i += 1;
                continue;
            }
        }
        let ch = text[i..].chars().next().unwrap_or(' ');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

fn escape_xml_attr(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for ch in value.chars() {
        match ch {
            '&' => out.push_str("&amp;"),
            '"' => out.push_str("&quot;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            _ => out.push(ch),
        }
    }
    out
}

pub(super) fn valid_machine_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}

fn clean_machine_name(value: &str) -> Option<&str> {
    let v = value.trim();
    if v.is_empty()
        || v.encode_utf16().count() > 256
        || v.chars().any(char::is_control)
        || v.contains(['\u{2028}', '\u{2029}'])
    {
        None
    } else {
        Some(v)
    }
}

fn to_wire_context_record(
    input: &ComposerContextRecordInput,
    used_ids: &mut HashSet<String>,
    index: usize,
    target_environment_id: Option<&str>,
) -> Result<Option<WireContextRecord>, ComposerContextError> {
    let mention_id = to_valid_mention_id(&input.mention_id, used_ids, index);
    match input.kind {
        ComposerContextRecordKind::Tab => {
            let Some(tab_id) = sanitize_context_field(Some(&input.primary_id)) else {
                return Ok(None);
            };
            Ok(Some(WireContextRecord::Tab {
                mention_id,
                tab_id,
                title: sanitize_context_label(input.label.as_deref()),
                url: sanitize_context_field(input.url.as_deref()),
                environment_id: sanitize_context_field(input.secondary_id.as_deref()),
                browser_instance_id: sanitize_context_field(input.browser_instance_id.as_deref()),
            }))
        }
        ComposerContextRecordKind::App => {
            let Some(app_bundle_id) = sanitize_context_field(Some(&input.primary_id)) else {
                return Ok(None);
            };
            Ok(Some(WireContextRecord::App {
                mention_id,
                app_bundle_id,
                name: sanitize_context_label(input.label.as_deref()),
            }))
        }
        ComposerContextRecordKind::Window => {
            let Some(window_id) = sanitize_context_field(Some(&input.primary_id)) else {
                return Ok(None);
            };
            let Some(app_bundle_id) = sanitize_context_field(input.secondary_id.as_deref()) else {
                return Ok(None);
            };
            Ok(Some(WireContextRecord::Window {
                mention_id,
                app_bundle_id,
                window_id,
                app_name: sanitize_context_label(input.secondary_label.as_deref()),
                window_title: sanitize_context_label(input.label.as_deref()),
            }))
        }
        ComposerContextRecordKind::Thread => {
            // A runtime id (`<env>::<id>`, `goat2-remote:<node>:<id>`) only means something to this client.
            let thread = ThreadRef::of_record(input);
            let Some(thread_id) = sanitize_context_field(Some(&thread.thread_id)) else {
                return Ok(None);
            };
            let machine = match sanitize_context_field(thread.node_id.as_deref()) {
                Some(node_id) if target_environment_id == Some(node_id.as_str()) => None,
                Some(node_id) if valid_machine_id(&node_id) => {
                    let name = sanitize_context_label(input.machine_name.as_deref())
                        .filter(|n| clean_machine_name(n).is_some())
                        .unwrap_or_else(|| node_id.clone());
                    Some(MachineRef { node_id, name })
                }
                _ => None,
            };
            Ok(Some(WireContextRecord::Thread {
                mention_id,
                thread_id,
                title: sanitize_context_label(input.label.as_deref()),
                machine,
                bot_id: sanitize_context_field(input.bot_id.as_deref()),
                bot_name: sanitize_context_label(input.bot_name.as_deref()),
            }))
        }
        ComposerContextRecordKind::Bot => {
            let Some(bot_id) = sanitize_context_field(Some(&input.primary_id)) else {
                return Ok(None);
            };
            Ok(Some(WireContextRecord::Bot {
                mention_id,
                bot_id,
                name: sanitize_context_label(input.label.as_deref()),
            }))
        }
    }
}

pub(super) fn derived_input(
    kind: ComposerContextRecordKind,
    primary_id: String,
    mention_id: String,
) -> ComposerContextRecordInput {
    ComposerContextRecordInput {
        kind,
        mention_id,
        primary_id,
        secondary_id: None,
        label: None,
        secondary_label: None,
        url: None,
        browser_instance_id: None,
        machine_node_id: None,
        machine_name: None,
        bot_id: None,
        bot_name: None,
        always_attach: false,
    }
}

fn derived_thread_input(thread: ThreadRef, mention_id: String) -> ComposerContextRecordInput {
    ComposerContextRecordInput {
        machine_node_id: thread.node_id,
        ..derived_input(
            ComposerContextRecordKind::Thread,
            thread.thread_id,
            mention_id,
        )
    }
}

/// A link label as the title it was written from: composer links escape brackets and backslashes.
fn unescape_link_label(label: &str) -> String {
    label
        .replace("&#91;", "[")
        .replace("&#93;", "]")
        .replace("\\\\", "\\")
}

fn render_readable_wire_reference(record: &WireContextRecord) -> String {
    match record {
        WireContextRecord::Thread {
            thread_id,
            title,
            machine,
            bot_id,
            ..
        } => {
            let noun = if bot_id.is_some() { "Bot" } else { "Thread" };
            let display = escape_readable_markdown_label(
                title
                    .as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(thread_id),
            );
            let safe_id = encode_link_part(thread_id.trim());
            match machine {
                Some(m) => format!(
                    "[{noun}: {display}](thread:{}:{safe_id})",
                    encode_link_part(m.node_id.trim())
                ),
                None => format!("[{noun}: {display}](thread:{safe_id})"),
            }
        }
        WireContextRecord::App {
            app_bundle_id,
            name,
            ..
        } => {
            let display = escape_readable_markdown_label(
                name.as_deref()
                    .filter(|s| !s.trim().is_empty())
                    .unwrap_or(app_bundle_id),
            );
            format!(
                "[@{display}](app:{})",
                encode_link_part(app_bundle_id.trim())
            )
        }
        WireContextRecord::Window {
            app_bundle_id,
            window_id,
            app_name,
            window_title,
            ..
        } => {
            let app_label = app_name
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .unwrap_or(app_bundle_id.as_str());
            let win_label = window_title
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty());
            let combined = match win_label {
                Some(wt) => format!("{app_label} · {wt}"),
                None => app_label.to_owned(),
            };
            let display = escape_readable_markdown_label(&combined);
            format!(
                "[@{display}](app:{}:{})",
                encode_link_part(app_bundle_id.trim()),
                encode_link_part(window_id.trim()),
            )
        }
        WireContextRecord::Tab {
            tab_id,
            title,
            url,
            environment_id,
            browser_instance_id,
            ..
        } => {
            let env = environment_id.as_deref().unwrap_or("local");
            let bi = browser_instance_id.as_deref().unwrap_or("default");
            let label = title.as_deref().unwrap_or(tab_id);
            let u = url.as_deref().unwrap_or("");
            format!("@tab({env}/{bi}/{tab_id}; {label}; {u})")
        }
        WireContextRecord::Bot { bot_id, name, .. } => {
            let handle = name
                .as_deref()
                .filter(|s| !s.trim().is_empty())
                .unwrap_or(bot_id);
            format!("@{handle}")
        }
    }
}

fn format_inline_fallback_xml_entry(record: &WireContextRecord) -> String {
    match record {
        WireContextRecord::Thread {
            mention_id,
            thread_id,
            title,
            machine,
            ..
        } => {
            let mut lines = vec![
                format!("title: {}", title.as_deref().unwrap_or(thread_id)),
                format!("threadId: {thread_id}"),
            ];
            if let Some(m) = machine {
                lines.push(format!("host: {}", m.name));
                lines.push(format!("environmentId: {}", m.node_id));
            }
            format!(
                "<context kind=\"thread\" id=\"{}\">\n{}\n</context>",
                escape_xml_attr(mention_id),
                escape_xml_payload_tags(&lines.join("\n"))
            )
        }
        WireContextRecord::App {
            mention_id,
            app_bundle_id,
            name,
        } => {
            let app_name = name.as_deref().unwrap_or(app_bundle_id);
            let body = format!(
                "capability: computer-use\napp: {app_name}\nappId: {app_bundle_id}\n{WEB_PAGE_ROUTING}"
            );
            format!(
                "<context kind=\"capability\" id=\"{}\">\n{}\n</context>",
                escape_xml_attr(mention_id),
                escape_xml_payload_tags(&body)
            )
        }
        WireContextRecord::Window {
            mention_id,
            app_bundle_id,
            window_id,
            app_name,
            window_title,
        } => {
            let mut lines = vec![
                format!("appBundleId: {app_bundle_id}"),
                format!("windowId: {window_id}"),
            ];
            if let Some(an) = app_name {
                lines.push(format!("appName: {an}"));
            }
            if let Some(wt) = window_title {
                lines.push(format!("windowTitle: {wt}"));
            }
            format!(
                "<context kind=\"window\" id=\"{}\">\n{}\n</context>",
                escape_xml_attr(mention_id),
                escape_xml_payload_tags(&lines.join("\n"))
            )
        }
        WireContextRecord::Tab {
            mention_id,
            tab_id,
            title,
            url,
            environment_id,
            browser_instance_id,
        } => {
            let mut lines = vec![format!("tabId: {tab_id}")];
            if let Some(e) = environment_id {
                lines.push(format!("environmentId: {e}"));
            }
            if let Some(b) = browser_instance_id {
                lines.push(format!("browserInstanceId: {b}"));
            }
            if let Some(t) = title {
                lines.push(format!("titleAtMention: {t}"));
            }
            if let Some(u) = url {
                lines.push(format!("urlAtMention: {u}"));
            }
            format!(
                "<context kind=\"preview-tab\" id=\"{}\">\n{}\n</context>",
                escape_xml_attr(mention_id),
                escape_xml_payload_tags(&lines.join("\n"))
            )
        }
        WireContextRecord::Bot {
            mention_id,
            bot_id,
            name,
        } => {
            let body = format!(
                "botId: {bot_id}\nname: {}",
                name.as_deref().unwrap_or(bot_id)
            );
            format!(
                "<context kind=\"bot\" id=\"{}\">\n{}\n</context>",
                escape_xml_attr(mention_id),
                escape_xml_payload_tags(&body)
            )
        }
    }
}

/// Canonical send-path serializer for `send_input`, `start_thread`, `create_side_chat`,
/// `goatBotSend`, and `rewind_branch`:
/// - Strips orphaned context records deleted from draft text (unless `always_attach == true`)
/// - Attaches the thread or app a link names (`goat-thread://v1/<id>`, `goat-context://v1/app/<app id>`, `app_<hex>`
///   chips), through the caller's record of it when there is one
/// - Enforces bot-record path restrictions & `MAX_COMPOSER_CONTEXT_RECORDS` (32)
/// - Emits wire-validated `ComposerContextRecord` JSON array (or inline `<goat_context version="1">`
///   fallback when `options.structured_records == false`)
/// - Expands `@Browser`, `@Computer`, and `@Phone` chips outside code blocks into provider markers
///   and `<goat_context version="1">` XML entries.
pub fn prepare_composer_message_for_send(
    send_path: ComposerSendPath,
    text: &str,
    records: &[ComposerContextRecordInput],
    options: ComposerSendSerializeOptions,
) -> Result<PreparedComposerMessage, ComposerContextError> {
    let target_environment_id = options
        .target_environment_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());

    // Links outside code blocks, first mention first, and the caller records they stand for.
    let mut links: Vec<(ComposerLinkTarget, String, LinkResolution)> = Vec::new();
    let mut seen_links: HashSet<ComposerLinkTarget> = HashSet::new();
    let mut referenced: HashSet<usize> = HashSet::new();
    let mut referenced_ids: HashSet<String> = HashSet::new();
    let _ = replace_outside_code(text, |segment| {
        for r in scan_inline_context_refs_in_segment(segment) {
            // An image only ever names a record the caller attached under its context id.
            let mut by_id = false;
            if let ComposerLinkTarget::Context { context_id, .. } = &r.target {
                by_id = true;
                referenced_ids.insert(context_id.clone());
            }
            let resolution = match resolve_link(&r.target, records, target_environment_id) {
                LinkResolution::Record(idx) if !r.is_image || by_id => LinkResolution::Record(idx),
                _ if r.is_image => continue,
                other => other,
            };
            if let LinkResolution::Record(idx) = resolution {
                referenced.insert(idx);
            }
            if seen_links.insert(r.target.clone()) {
                links.push((r.target, r.label.to_owned(), resolution));
            }
        }
        String::new()
    });

    let allows_bot = send_path == ComposerSendPath::GoatBotSend;

    let mut used_ids: HashSet<String> = HashSet::new();
    let mut wire_records: Vec<WireContextRecord> = Vec::new();
    let mut fallback_xml_entries: Vec<String> = Vec::new();
    let mut wire_by_index: HashMap<usize, WireContextRecord> = HashMap::new();
    let mut stripped_record_count = 0u32;
    let mut bot_target_id: Option<String> = None;
    let mut accepted_record_count = 0usize;

    for (idx, rec) in records.iter().enumerate() {
        let is_referenced = rec.always_attach
            || referenced.contains(&idx)
            || referenced_ids.contains(&rec.mention_id);
        if !is_referenced {
            stripped_record_count = stripped_record_count.saturating_add(1);
            continue;
        }
        if rec.kind == ComposerContextRecordKind::Bot && !allows_bot {
            stripped_record_count = stripped_record_count.saturating_add(1);
            continue;
        }
        let Some(wire) = to_wire_context_record(rec, &mut used_ids, idx, target_environment_id)?
        else {
            stripped_record_count = stripped_record_count.saturating_add(1);
            continue;
        };
        if let WireContextRecord::Bot { ref bot_id, .. } = wire {
            if let Some(ref existing_bot_id) = bot_target_id {
                if existing_bot_id != bot_id {
                    return Err(ComposerContextError::MultipleBotTargets);
                }
                // Duplicate mention of the same bot target: reuse its mapping without duplicating.
                wire_by_index.insert(idx, wire);
                continue;
            }
            bot_target_id = Some(bot_id.clone());
        }
        if accepted_record_count >= MAX_COMPOSER_CONTEXT_RECORDS {
            return Err(ComposerContextError::TooManyRecords {
                count: accepted_record_count + 1,
                max: MAX_COMPOSER_CONTEXT_RECORDS,
            });
        }
        accepted_record_count += 1;
        wire_by_index.insert(idx, wire.clone());
        if options.structured_records {
            wire_records.push(wire);
        } else {
            fallback_xml_entries.push(format_inline_fallback_xml_entry(&wire));
        }
    }

    // Then the threads and apps only a link names. Past the limit they stay readable in the text, as on both phones.
    let mut wire_by_link: HashMap<ComposerLinkTarget, WireContextRecord> = HashMap::new();
    let mut derived: HashMap<(bool, String, Option<String>), WireContextRecord> = HashMap::new();
    for (position, (target, label, resolution)) in links.into_iter().enumerate() {
        let input = match resolution {
            LinkResolution::Record(idx) => {
                if let Some(wire) = wire_by_index.get(&idx) {
                    wire_by_link.insert(target, wire.clone());
                }
                continue;
            }
            LinkResolution::Text => continue,
            LinkResolution::Thread {
                target: thread,
                mention_id,
            } => derived_thread_input(thread, mention_id),
            LinkResolution::App { app_id, mention_id } => {
                derived_input(ComposerContextRecordKind::App, app_id, mention_id)
            }
        };
        let names = (
            input.kind == ComposerContextRecordKind::Thread,
            input.primary_id.clone(),
            input.machine_node_id.clone(),
        );
        if let Some(wire) = derived.get(&names) {
            wire_by_link.insert(target, wire.clone());
            continue;
        }
        let labelled = ComposerContextRecordInput {
            label: Some(unescape_link_label(&label)),
            ..input
        };
        let index = records.len() + position;
        let Some(wire) =
            to_wire_context_record(&labelled, &mut used_ids, index, target_environment_id)?
        else {
            continue;
        };
        if accepted_record_count < MAX_COMPOSER_CONTEXT_RECORDS {
            accepted_record_count += 1;
            if options.structured_records {
                wire_records.push(wire.clone());
            } else {
                fallback_xml_entries.push(format_inline_fallback_xml_entry(&wire));
            }
        }
        wire_by_link.insert(target, wire.clone());
        derived.insert(names, wire);
    }

    // Validate non-bot wire records against the canonical host validator.
    let non_bot_records: Vec<WireContextRecord> = wire_records
        .iter()
        .filter(|r| !matches!(r, WireContextRecord::Bot { .. }))
        .cloned()
        .collect();
    if let Err(reason) =
        goat2_contracts::context::validate_composer_context_records(&non_bot_records)
    {
        return Err(ComposerContextError::InvalidField {
            field: "contextRecords".to_owned(),
            reason,
        });
    }

    // Rewrite inline references outside code blocks (wire references -> readable form,
    // capability chips -> provider markers).
    let mut capabilities: Vec<ComposerCapabilityKind> = Vec::new();
    let mut seen_caps: HashSet<ComposerCapabilityKind> = HashSet::new();

    let rewritten_body = replace_outside_code(text, |segment| {
        let refs = scan_inline_context_refs_in_segment(segment);
        let after_mapped = if refs.is_empty() {
            segment.to_owned()
        } else {
            let mut out = String::with_capacity(segment.len());
            let mut cursor = 0usize;
            for r in refs {
                let is_thread_link = matches!(r.target, ComposerLinkTarget::Thread { .. });
                if is_thread_link && options.keep_thread_links {
                    continue;
                }
                // The caller's own context ids also stand behind images. A thread or app link never does.
                if r.is_image && !matches!(r.target, ComposerLinkTarget::Context { .. }) {
                    continue;
                }
                if let Some(wire) = wire_by_link.get(&r.target) {
                    out.push_str(&segment[cursor..r.start]);
                    out.push_str(&render_readable_wire_reference(wire));
                    cursor = r.end;
                }
            }
            out.push_str(&segment[cursor..]);
            out
        };
        replace_draft_and_context_capabilities(&after_mapped, &mut capabilities, &mut seen_caps)
    });

    let mut xml_entries: Vec<String> = capabilities
        .iter()
        .map(|c| c.xml_entry().to_owned())
        .collect();
    xml_entries.extend(fallback_xml_entries);

    let final_text = if xml_entries.is_empty() {
        rewritten_body
    } else if rewritten_body.is_empty() {
        format!(
            "{CONTEXT_ENVELOPE_OPEN}\n{}\n{CONTEXT_ENVELOPE_CLOSE}",
            xml_entries.join("\n")
        )
    } else {
        format!(
            "{rewritten_body}\n\n{CONTEXT_ENVELOPE_OPEN}\n{}\n{CONTEXT_ENVELOPE_CLOSE}",
            xml_entries.join("\n")
        )
    };

    let mut has_remote_thread_context = false;
    let mut remote_seen: HashSet<String> = HashSet::new();
    let mut remote_thread_machine_names = Vec::new();
    for rec in &wire_records {
        if let WireContextRecord::Thread {
            machine: Some(m), ..
        } = rec
        {
            has_remote_thread_context = true;
            let label = if m.name.trim().is_empty() {
                m.node_id.clone()
            } else {
                m.name.trim().to_owned()
            };
            if remote_seen.insert(label.clone()) {
                remote_thread_machine_names.push(label);
            }
        }
    }

    let context_records_json =
        serde_json::to_string(&wire_records).map_err(|e| ComposerContextError::InvalidField {
            field: "contextRecords".to_owned(),
            reason: e.to_string(),
        })?;

    Ok(PreparedComposerMessage {
        text: final_text,
        context_records_json,
        context_record_count: wire_records.len() as u32,
        capabilities,
        has_remote_thread_context,
        remote_thread_machine_names,
        bot_target_id,
        stripped_record_count,
    })
}
