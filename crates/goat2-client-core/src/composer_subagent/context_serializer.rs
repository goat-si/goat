// Parity-Pair: packages/goat2-client/src/composerContext.ts
//! R-20D (Part 3): Canonical `ComposerContextRecord` wire serializer & `<goat_context version="1">`
//! capability/context envelope expander, display extractor, and draft collapser.
//!
//! Matches Desktop (`apps/web/src/composer/composerCapabilityContext.ts`,
//! `packages/shared/src/composerContextReferences.ts`, `packages/goat2-client/src/composerContext.ts`)
//! and RN (`packages/client-runtime/src/goat2/commandMethod.ts:415-586`) as well as the Rust host
//! contract (`crates/goat2-contracts/src/context.rs`).

use std::collections::{HashMap, HashSet};

use super::context_codec::{format_inline_fallback_xml_entry, render_readable_wire_reference};
use super::context_envelope::{
    collapse_goat_context_for_draft, rewrite_context_links, scan_context_links,
    with_context_envelope,
};
use super::context_links::{ComposerLinkTarget, LinkResolution, ThreadRef, resolve_link};

use goat2_contracts::context::{
    ComposerContextRecord as WireContextRecord, MAX_COMPOSER_CONTEXT_RECORDS,
    MAX_CONTEXT_FIELD_CHARS, MAX_CONTEXT_ID_CHARS, MAX_CONTEXT_LABEL_CHARS,
};
use goat2_contracts::machine::MachineRef;
use serde::{Deserialize, Serialize};
use thiserror::Error;

pub(super) const CONTEXT_ENVELOPE_OPEN: &str = "<goat_context version=\"1\">";
pub(super) const CONTEXT_ENVELOPE_CLOSE: &str = "</goat_context>";

pub(super) const WEB_PAGE_ROUTING: &str = "Web pages, even in a browser the user names such as Chrome, go through GOAT's browser: screen.tab() or screen.openTab() in goat_screen_run, or the GOAT preview tools. screen.app() is for native apps and a browser's own dialogs, never for page content.";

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

fn strip_control_chars(value: &str) -> String {
    value.chars().filter(|c| !c.is_control()).collect()
}

fn truncate_code_points(value: &str, max_chars: usize) -> String {
    if value.chars().count() <= max_chars {
        return value.to_owned();
    }
    value.chars().take(max_chars).collect()
}

pub(super) fn sanitize_context_label(raw: Option<&str>) -> Option<String> {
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

/// The character itself where a mention id can hold it, else an underscore.
pub(super) fn mention_id_char(c: char) -> char {
    if c.is_ascii_alphanumeric() || c == '-' {
        c
    } else {
        '_'
    }
}

fn to_valid_mention_id(raw: &str, used: &mut HashSet<String>, index: usize) -> String {
    let mut base: String = raw
        .chars()
        .map(mention_id_char)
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

pub(super) fn valid_machine_id(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 256
        && s.bytes()
            .enumerate()
            .all(|(i, b)| b.is_ascii_alphanumeric() || (i > 0 && matches!(b, b'.' | b'_' | b'-')))
}

/// The name as the host takes it: at most 256 UTF-16 units, never cut inside a character.
fn clean_machine_name(value: Option<&str>) -> Option<String> {
    let mut units = 0;
    let name: String = sanitize_context_label(value)?
        .chars()
        .take_while(|c| {
            units += c.len_utf16();
            units <= 256
        })
        .collect();
    // The host trims this mark as well, and refuses a name with nothing else.
    let name = name.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    (!name.is_empty()).then(|| name.to_owned())
}

fn to_wire_context_record(
    input: &ComposerContextRecordInput,
    used_ids: &mut HashSet<String>,
    index: usize,
    target_environment_id: Option<&str>,
) -> Option<WireContextRecord> {
    let mention_id = to_valid_mention_id(&input.mention_id, used_ids, index);
    match input.kind {
        ComposerContextRecordKind::Tab => {
            let tab_id = sanitize_context_field(Some(&input.primary_id))?;
            Some(WireContextRecord::Tab {
                mention_id,
                tab_id,
                title: sanitize_context_label(input.label.as_deref()),
                url: sanitize_context_field(input.url.as_deref()),
                environment_id: sanitize_context_field(input.secondary_id.as_deref()),
                browser_instance_id: sanitize_context_field(input.browser_instance_id.as_deref()),
            })
        }
        ComposerContextRecordKind::App => {
            let app_bundle_id = sanitize_context_field(Some(&input.primary_id))?;
            Some(WireContextRecord::App {
                mention_id,
                app_bundle_id,
                name: sanitize_context_label(input.label.as_deref()),
            })
        }
        ComposerContextRecordKind::Window => {
            let window_id = sanitize_context_field(Some(&input.primary_id))?;
            let app_bundle_id = sanitize_context_field(input.secondary_id.as_deref())?;
            Some(WireContextRecord::Window {
                mention_id,
                app_bundle_id,
                window_id,
                app_name: sanitize_context_label(input.secondary_label.as_deref()),
                window_title: sanitize_context_label(input.label.as_deref()),
            })
        }
        ComposerContextRecordKind::Thread => {
            // A runtime id (`<env>::<id>`, `goat2-remote:<node>:<id>`) only means something to this client.
            let thread = ThreadRef::of_record(input);
            let thread_id = sanitize_context_field(Some(&thread.thread_id))?;
            let machine = match thread.node_id.as_deref().map(str::trim) {
                Some(node_id) if target_environment_id != Some(node_id) => {
                    // Without its machine the record would name another thread, one of the target.
                    if !valid_machine_id(node_id) {
                        return None;
                    }
                    Some(MachineRef {
                        node_id: node_id.to_owned(),
                        name: clean_machine_name(input.machine_name.as_deref())
                            .unwrap_or_else(|| node_id.to_owned()),
                    })
                }
                _ => None,
            };
            Some(WireContextRecord::Thread {
                mention_id,
                thread_id,
                title: sanitize_context_label(input.label.as_deref()),
                machine,
                bot_id: sanitize_context_field(input.bot_id.as_deref()),
                bot_name: sanitize_context_label(input.bot_name.as_deref()),
            })
        }
        ComposerContextRecordKind::Bot => {
            let bot_id = sanitize_context_field(Some(&input.primary_id))?;
            Some(WireContextRecord::Bot {
                mention_id,
                bot_id,
                name: sanitize_context_label(input.label.as_deref()),
            })
        }
    }
}

/// The wire records of a message: cleaned, one for each target, at most 32.
pub(super) struct WireRecords<'a> {
    target_environment_id: Option<&'a str>,
    used_ids: HashSet<String>,
    by_target: HashMap<String, WireContextRecord>,
    pub(super) kept: Vec<WireContextRecord>,
}

impl<'a> WireRecords<'a> {
    pub(super) fn new(target_environment_id: Option<&'a str>) -> Self {
        Self {
            target_environment_id,
            used_ids: HashSet::new(),
            by_target: HashMap::new(),
            kept: Vec::new(),
        }
    }

    /// The record a target has on the wire. Past the limit its links stay readable in the text, as on both phones.
    pub(super) fn add(
        &mut self,
        input: &ComposerContextRecordInput,
        index: usize,
    ) -> Option<WireContextRecord> {
        let wire =
            to_wire_context_record(input, &mut self.used_ids, index, self.target_environment_id)?;
        // Cleaned fields hold no line break, so the parts stay apart.
        let target = match &wire {
            WireContextRecord::Tab {
                tab_id,
                environment_id,
                browser_instance_id,
                ..
            } => format!("tab\n{tab_id}\n{environment_id:?}\n{browser_instance_id:?}"),
            WireContextRecord::App { app_bundle_id, .. } => format!("app\n{app_bundle_id}"),
            WireContextRecord::Window {
                app_bundle_id,
                window_id,
                ..
            } => format!("window\n{app_bundle_id}\n{window_id}"),
            WireContextRecord::Thread {
                thread_id, machine, ..
            } => format!(
                "thread\n{thread_id}\n{:?}",
                machine.as_ref().map(|m| &m.node_id)
            ),
            WireContextRecord::Bot { bot_id, .. } => format!("bot\n{bot_id}"),
        };
        if let Some(known) = self.by_target.get(&target) {
            return Some(known.clone());
        }
        self.by_target.insert(target, wire.clone());
        if self.kept.len() < MAX_COMPOSER_CONTEXT_RECORDS {
            self.kept.push(wire.clone());
        }
        Some(wire)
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
    // A message that was prepared before gets its block once.
    let text = collapse_goat_context_for_draft(text);
    let target_environment_id = options
        .target_environment_id
        .as_deref()
        .map(str::trim)
        .filter(|id| !id.is_empty());

    let mut links: Vec<(ComposerLinkTarget, LinkResolution)> = Vec::new();
    let mut seen_links: HashSet<ComposerLinkTarget> = HashSet::new();
    let mut referenced: HashSet<usize> = HashSet::new();
    let mut referenced_ids: HashSet<String> = HashSet::new();
    for link in scan_context_links(&text) {
        // An image only ever names a record the caller attached under its context id.
        let mut by_id = false;
        if let ComposerLinkTarget::Context { context_id, .. } = &link.target {
            by_id = true;
            referenced_ids.insert(context_id.clone());
        }
        let resolution = resolve_link(&link.target, &link.label, records, target_environment_id);
        match resolution {
            LinkResolution::Record(idx) if !link.is_image || by_id => {
                referenced.insert(idx);
            }
            _ if link.is_image => continue,
            _ => {}
        }
        if seen_links.insert(link.target.clone()) {
            links.push((link.target, resolution));
        }
    }

    // The recipient first: the record limit must never drop it and send the message to the wrong bot.
    let mut order: Vec<usize> = (0..records.len()).collect();
    order.sort_by_key(|idx| records[*idx].kind != ComposerContextRecordKind::Bot);
    let mut wire_records = WireRecords::new(target_environment_id);
    let mut wire_by_index: HashMap<usize, WireContextRecord> = HashMap::new();
    let mut bot_target_id: Option<String> = None;
    for idx in order {
        let rec = &records[idx];
        let is_referenced = rec.always_attach
            || referenced.contains(&idx)
            || referenced_ids.contains(&rec.mention_id);
        let is_allowed = rec.kind != ComposerContextRecordKind::Bot
            || send_path == ComposerSendPath::GoatBotSend;
        if !is_referenced || !is_allowed {
            continue;
        }
        let Some(wire) = wire_records.add(rec, idx) else {
            continue;
        };
        if let WireContextRecord::Bot { bot_id, .. } = &wire
            && bot_target_id.get_or_insert_with(|| bot_id.clone()) != bot_id
        {
            return Err(ComposerContextError::MultipleBotTargets);
        }
        wire_by_index.insert(idx, wire);
    }
    let stripped_record_count = (records.len() - wire_by_index.len()) as u32;

    let mut wire_by_link: HashMap<ComposerLinkTarget, WireContextRecord> = HashMap::new();
    for (position, (target, resolution)) in links.into_iter().enumerate() {
        let wire = match resolution {
            LinkResolution::Record(idx) => wire_by_index.get(&idx).cloned(),
            LinkResolution::Derived(record) => wire_records.add(&record, records.len() + position),
            LinkResolution::Text => None,
        };
        if let Some(wire) = wire {
            wire_by_link.insert(target, wire);
        }
    }
    let (wire_records, inline_entries): (Vec<_>, Vec<String>) = if options.structured_records {
        (wire_records.kept, Vec::new())
    } else {
        let entries = wire_records.kept.iter();
        (
            Vec::new(),
            entries.map(format_inline_fallback_xml_entry).collect(),
        )
    };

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

    let names_unresolved = matches!(
        send_path,
        ComposerSendPath::StartThread | ComposerSendPath::GoatBotSend
    );
    let mut capabilities: Vec<ComposerCapabilityKind> = Vec::new();
    let body = rewrite_context_links(&text, |link| {
        let context_kind = match &link.target {
            ComposerLinkTarget::Thread { .. } | ComposerLinkTarget::SentThread { .. }
                if options.keep_thread_links =>
            {
                return None;
            }
            ComposerLinkTarget::Context { kind, .. } => Some(kind.as_str()),
            ComposerLinkTarget::Unreadable => Some(""),
            _ if link.is_image => return None,
            _ => None,
        };
        if let Some(wire) = wire_by_link.get(&link.target) {
            let reference = render_readable_wire_reference(wire);
            let is_bot = matches!(
                link.target,
                ComposerLinkTarget::SentThread { is_bot: true, .. }
            );
            return Some(if is_bot {
                reference.replacen("[Thread: ", "[Bot: ", 1)
            } else {
                reference
            });
        }
        if let Some(cap) = link.capability() {
            if !capabilities.contains(&cap) {
                capabilities.push(cap);
            }
            return Some(cap.provider_marker().to_owned());
        }
        // A tab link names nothing without its record, and a new thread or a bot cannot open any context link.
        let only_name = context_kind.is_some_and(|kind| names_unresolved || kind == "tab");
        (only_name && !link.is_image).then(|| link.label.clone())
    });
    let mut entries: Vec<String> = capabilities
        .iter()
        .map(|c| c.xml_entry().to_owned())
        .collect();
    entries.extend(inline_entries);
    let final_text = with_context_envelope(body, entries);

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
