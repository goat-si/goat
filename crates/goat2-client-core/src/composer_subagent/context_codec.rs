//! Text and JSON forms of context records: the reference a sent message shows, the envelope entry for a host without
//! structured records, saved record lists, and the links of a draft.

use goat2_contracts::context::{
    ComposerContextRecord as WireContextRecord, MAX_COMPOSER_CONTEXT_RECORDS, MAX_CONTEXT_ID_CHARS,
    validate_composer_context_records,
};
use serde_json::Value;

use super::context_envelope::{
    ByteRange, closed_code_ranges, collapse_goat_context_for_draft, quoted_ranges,
    rewrite_context_links, scan_context_links,
};
use super::context_links::{ComposerLinkTarget, LinkResolution, encode_link_part, resolve_link};
use super::context_serializer::{
    ComposerCapabilityKind, ComposerContextError, ComposerContextRecordInput,
    ComposerContextRecordKind, WEB_PAGE_ROUTING, WireRecords, derived_input, mention_id_char,
    sanitize_context_label,
};

/// A link of a draft, outside code: a capability or the record it names. The ids a link does not carry are empty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ComposerContextLink {
    pub label: String,
    pub capability: Option<ComposerCapabilityKind>,
    pub record: Option<ComposerContextRecordInput>,
    pub range_start_utf16: u32,
    pub range_end_utf16: u32,
}

fn invalid_records(reason: impl ToString) -> ComposerContextError {
    ComposerContextError::InvalidField {
        field: "contextRecords".to_owned(),
        reason: reason.to_string(),
    }
}

fn input_of(record: WireContextRecord) -> ComposerContextRecordInput {
    use ComposerContextRecordKind as Kind;
    match record {
        WireContextRecord::Tab {
            mention_id,
            tab_id,
            title,
            url,
            environment_id,
            browser_instance_id,
        } => ComposerContextRecordInput {
            label: title,
            url,
            secondary_id: environment_id,
            browser_instance_id,
            ..derived_input(Kind::Tab, tab_id, mention_id)
        },
        WireContextRecord::App {
            mention_id,
            app_bundle_id,
            name,
        } => ComposerContextRecordInput {
            label: name,
            ..derived_input(Kind::App, app_bundle_id, mention_id)
        },
        WireContextRecord::Window {
            mention_id,
            app_bundle_id,
            window_id,
            app_name,
            window_title,
        } => ComposerContextRecordInput {
            secondary_id: Some(app_bundle_id),
            label: window_title,
            secondary_label: app_name,
            ..derived_input(Kind::Window, window_id, mention_id)
        },
        WireContextRecord::Thread {
            mention_id,
            thread_id,
            title,
            machine,
            bot_id,
            bot_name,
        } => {
            let (machine_node_id, machine_name) = machine.map(|m| (m.node_id, m.name)).unzip();
            ComposerContextRecordInput {
                label: title,
                machine_node_id,
                machine_name,
                bot_id,
                bot_name,
                ..derived_input(Kind::Thread, thread_id, mention_id)
            }
        }
        WireContextRecord::Bot {
            mention_id,
            bot_id,
            name,
        } => ComposerContextRecordInput {
            label: name,
            // No link names the recipient of a message.
            always_attach: true,
            ..derived_input(Kind::Bot, bot_id, mention_id)
        },
    }
}

fn clean_records(records: &[ComposerContextRecordInput]) -> Vec<WireContextRecord> {
    let mut wire = WireRecords::new(None);
    for (index, record) in records.iter().enumerate() {
        wire.add(record, index);
    }
    wire.kept
}

/// Reads a saved record list. A row this version cannot read is left out, so one bad row does not lose a draft.
pub fn decode_context_records(
    json: &str,
) -> Result<Vec<ComposerContextRecordInput>, ComposerContextError> {
    let rows: Vec<Value> = serde_json::from_str(json).map_err(invalid_records)?;
    let records: Vec<ComposerContextRecordInput> = rows
        .into_iter()
        .filter_map(|row| serde_json::from_value(row).ok().map(input_of))
        .collect();
    Ok(clean_records(&records).into_iter().map(input_of).collect())
}

/// Writes records as wire JSON: cleaned, one for each target, at most 32.
pub fn encode_context_records(
    records: &[ComposerContextRecordInput],
) -> Result<String, ComposerContextError> {
    serde_json::to_string(&clean_records(records)).map_err(invalid_records)
}

/// Checks a wire record list by the rules of the host and returns its length. Nothing is repaired.
pub fn validate_context_records(json: &str) -> Result<u32, ComposerContextError> {
    let records: Vec<WireContextRecord> = serde_json::from_str(json).map_err(invalid_records)?;
    let count = records.len();
    if count > MAX_COMPOSER_CONTEXT_RECORDS {
        let max = MAX_COMPOSER_CONTEXT_RECORDS;
        return Err(ComposerContextError::TooManyRecords { count, max });
    }
    // The host takes the recipient out before it checks the rest, so its mention id may repeat.
    let (mut context, mut bots) = (Vec::new(), Vec::new());
    for record in records {
        match record {
            WireContextRecord::Bot {
                mention_id,
                bot_id,
                name,
            } => bots.push(WireContextRecord::App {
                mention_id,
                app_bundle_id: bot_id,
                name,
            }),
            other => context.push(other),
        }
    }
    if bots.len() > 1 {
        return Err(ComposerContextError::MultipleBotTargets);
    }
    validate_composer_context_records(&bots)
        .map_err(|reason| invalid_records(reason.replace("appBundleId", "botId")))?;
    validate_composer_context_records(&context).map_err(invalid_records)?;
    Ok(count as u32)
}

fn utf16_ranges(text: &str, ranges: impl Iterator<Item = ByteRange>) -> Vec<(u32, u32)> {
    let (mut at, mut units) = (0usize, 0u32);
    let mut offset = |to: usize| {
        units += text[at..to].encode_utf16().count() as u32;
        at = to;
        units
    };
    ranges.map(|r| (offset(r.start), offset(r.end))).collect()
}

/// The closed fences and code spans of a text, in UTF-16 units and in order.
pub fn closed_code_ranges_utf16(text: &str) -> Vec<(u32, u32)> {
    utf16_ranges(text, closed_code_ranges(text).into_iter())
}

fn record_by_id(target: &ComposerLinkTarget) -> Option<ComposerContextRecordInput> {
    let ComposerLinkTarget::Context { kind, context_id } = target else {
        return None;
    };
    let kind = match kind.as_str() {
        "tab" => ComposerContextRecordKind::Tab,
        "app" => ComposerContextRecordKind::App,
        "window" => ComposerContextRecordKind::Window,
        "thread" => ComposerContextRecordKind::Thread,
        "bot" => ComposerContextRecordKind::Bot,
        _ => return None,
    };
    Some(derived_input(kind, String::new(), context_id.clone()))
}

/// The capability, app, window, tab, thread and bot links of a draft, for its chips and for looking up their records.
pub fn context_draft_links(text: &str) -> Vec<ComposerContextLink> {
    let links = scan_context_links(text);
    let ranges = utf16_ranges(text, links.iter().map(|link| link.range));
    links
        .into_iter()
        .zip(ranges)
        .filter(|(link, _)| !link.is_image)
        .filter_map(|(link, (range_start_utf16, range_end_utf16))| {
            let capability = link.capability();
            let record = match resolve_link(&link.target, &link.label, &[], None) {
                _ if capability.is_some() => None,
                LinkResolution::Derived(record) => Some(*record),
                _ => Some(ComposerContextRecordInput {
                    label: Some(link.label.clone()),
                    ..record_by_id(&link.target)?
                }),
            };
            Some(ComposerContextLink {
                label: link.label,
                capability,
                record,
                range_start_utf16,
                range_end_utf16,
            })
        })
        .collect()
}

/// A message with its links as plain names, for the title of a new thread.
pub fn context_plain_text(text: &str) -> String {
    rewrite_context_links(&collapse_goat_context_for_draft(text), |link| {
        (!link.is_image).then(|| link.label.clone())
    })
}

/// The reference a sent message shows for a record, such as `[Thread: Title](thread:id)`, which a composer reads back.
pub fn format_context_reference(record: &ComposerContextRecordInput) -> Option<String> {
    let wire = WireRecords::new(None).add(record, 0)?;
    Some(render_readable_wire_reference(&wire))
}

/// Writes `[Title](goat-context://v1/tab/<mention id>)`. Sending puts the address of the tab in.
pub fn serialize_composer_tab_link(title: &str, mention_id: &str) -> Option<String> {
    let valid = (1..=MAX_CONTEXT_ID_CHARS).contains(&mention_id.len())
        && mention_id.chars().all(|c| mention_id_char(c) == c);
    let title = sanitize_context_label(Some(title)).unwrap_or_else(|| mention_id.to_owned());
    valid.then(|| {
        let label = escape_readable_markdown_label(&title);
        format!("[{label}](goat-context://v1/tab/{mention_id})")
    })
}

/// A mention id for a target. A seed a mention cannot hold as it is gets a hash, so two seeds never share an id.
pub fn context_mention_id(prefix: &str, seed: &str) -> String {
    let body: String = seed.chars().map(mention_id_char).take(96).collect();
    if body == seed && !seed.is_empty() {
        return format!("{prefix}_{body}");
    }
    let hash = seed.bytes().fold(0xcbf2_9ce4_8422_2325_u64, |hash, byte| {
        (hash ^ u64::from(byte)).wrapping_mul(0x0100_0000_01b3)
    });
    format!("{prefix}_{body}_{hash:016x}")
}

fn length_ignoring_case(text: &str, name: &str) -> Option<usize> {
    let mut chars = text.char_indices();
    for wanted in name.chars() {
        let (_, found) = chars.next()?;
        if !found.to_lowercase().eq(wanted.to_lowercase()) {
            return None;
        }
    }
    Some(chars.next().map_or(text.len(), |(at, _)| at))
}

/// Turns a typed `@browser`, `@computer` or `@phone`, and the `@Name` of a picked app, into the link the send path reads.
/// Only for a composer that writes mentions as plain text. A Korean particle may follow an app's name.
pub fn link_plain_mentions(text: &str, apps: &[ComposerContextRecordInput]) -> String {
    let mut names: Vec<(&str, bool, String)> = apps
        .iter()
        .filter(|app| app.kind == ComposerContextRecordKind::App)
        .filter_map(|app| {
            let name = app.label.as_deref()?.trim().trim_start_matches('@');
            (!name.is_empty()).then_some((name, true, format_context_reference(app)?))
        })
        .collect();
    names.sort_by_key(|(name, ..)| std::cmp::Reverse(name.len()));
    for (name, capability) in [
        ("browser", ComposerCapabilityKind::Browser),
        ("computer", ComposerCapabilityKind::ComputerUse),
        ("phone", ComposerCapabilityKind::Phone),
    ] {
        names.push((name, false, capability.draft_markdown().to_owned()));
    }
    let mut quoted = quoted_ranges(text);
    quoted.sort_by_key(|range| range.start);
    let mut quoted = quoted.into_iter().peekable();
    let mut quoted_end = 0;

    let mut out = String::with_capacity(text.len());
    let mut cursor = 0;
    for (at, _) in text.match_indices('@') {
        while let Some(range) = quoted.next_if(|range| range.start <= at) {
            quoted_end = quoted_end.max(range.end);
        }
        let before = text[..at].chars().next_back();
        if at < cursor
            || at < quoted_end
            || before.is_some_and(|c| c.is_alphanumeric() || "[!_-".contains(c))
        {
            continue;
        }
        let rest = &text[at + 1..];
        let found = names.iter().find_map(|(name, is_app, link)| {
            let len = length_ignoring_case(rest, name)?;
            let mut after = rest[len..].chars();
            let next = after.next();
            let is_domain = next == Some('.') && after.next().is_some_and(char::is_alphanumeric);
            let ends = next.is_none_or(|c| {
                let continues = c.is_alphanumeric() && (c.is_ascii() || !is_app);
                !continues && !is_domain && !matches!(c, '_' | '-' | ':')
            });
            ends.then_some((len, link))
        });
        if let Some((len, link)) = found {
            out.push_str(&text[cursor..at]);
            out.push_str(link);
            cursor = at + 1 + len;
        }
    }
    out.push_str(&text[cursor..]);
    out
}

/// Brackets would end a label early, and a backtick could make the link code for the next reader.
fn escape_readable_markdown_label(label: &str) -> String {
    let collapsed = label.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut out = String::with_capacity(collapsed.len());
    for ch in collapsed.chars() {
        match ch {
            '[' => out.push_str("&#91;"),
            ']' => out.push_str("&#93;"),
            '\\' => out.push_str("\\\\"),
            '`' => out.push('\''),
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

pub(super) fn render_readable_wire_reference(record: &WireContextRecord) -> String {
    let named = |label: &Option<String>, fallback: &str| {
        escape_readable_markdown_label(label.as_deref().unwrap_or(fallback))
    };
    match record {
        WireContextRecord::Thread {
            thread_id,
            title,
            machine,
            bot_id,
            ..
        } => {
            let noun = if bot_id.is_some() { "Bot" } else { "Thread" };
            let node = machine.as_ref().map_or_else(String::new, |m| {
                format!("{}:", encode_link_part(&m.node_id))
            });
            let title = named(title, thread_id);
            format!(
                "[{noun}: {title}](thread:{node}{})",
                encode_link_part(thread_id)
            )
        }
        WireContextRecord::App {
            app_bundle_id: app,
            name,
            ..
        } => {
            let name = named(name, app);
            let name = name.strip_prefix('@').unwrap_or(&name);
            format!("[@{name}](app:{})", encode_link_part(app))
        }
        WireContextRecord::Window {
            app_bundle_id: app,
            window_id,
            app_name,
            window_title,
            ..
        } => {
            let title = window_title
                .as_ref()
                .map_or_else(String::new, |t| format!(" · {t}"));
            let label = format!("{}{title}", app_name.as_deref().unwrap_or(app));
            let label = escape_readable_markdown_label(&label);
            let (app, window) = (encode_link_part(app), encode_link_part(window_id));
            format!("[@{label}](app:{app}:{window})")
        }
        // A draft names a tab by its mention, so without an address only the name is left.
        WireContextRecord::Tab {
            tab_id, title, url, ..
        } => match url {
            None => title.as_ref().unwrap_or(tab_id).clone(),
            Some(url) => {
                let href = url
                    .replace(' ', "%20")
                    .replace('(', "%28")
                    .replace(')', "%29");
                format!("[{}]({href})", named(title, url))
            }
        },
        WireContextRecord::Bot { bot_id, name, .. } => {
            format!("@{}", name.as_ref().unwrap_or(bot_id))
        }
    }
}

pub(super) fn format_inline_fallback_xml_entry(record: &WireContextRecord) -> String {
    let line = |key: &str, value: &Option<String>| value.as_ref().map(|v| format!("{key}: {v}"));
    let (kind, lines) = match record {
        WireContextRecord::Thread {
            thread_id,
            title,
            machine,
            ..
        } => {
            let title = title.as_ref().unwrap_or(thread_id);
            let machine = machine
                .as_ref()
                .map(|m| format!("host: {}\nenvironmentId: {}", m.name, m.node_id));
            let thread = format!("title: {title}\nthreadId: {thread_id}");
            ("thread", vec![Some(thread), machine])
        }
        WireContextRecord::App {
            app_bundle_id: app,
            name,
            ..
        } => {
            let name = name.as_ref().unwrap_or(app);
            let body =
                format!("capability: computer-use\napp: {name}\nappId: {app}\n{WEB_PAGE_ROUTING}");
            ("capability", vec![Some(body)])
        }
        WireContextRecord::Window {
            app_bundle_id,
            window_id,
            app_name,
            window_title,
            ..
        } => {
            let target = format!("appBundleId: {app_bundle_id}\nwindowId: {window_id}");
            let names = [line("appName", app_name), line("windowTitle", window_title)];
            ("window", [vec![Some(target)], names.to_vec()].concat())
        }
        WireContextRecord::Tab {
            tab_id,
            title,
            url,
            environment_id,
            browser_instance_id,
            ..
        } => {
            let lines = vec![
                Some(format!("tabId: {tab_id}")),
                line("environmentId", environment_id),
                line("browserInstanceId", browser_instance_id),
                line("titleAtMention", title),
                line("urlAtMention", url),
            ];
            ("preview-tab", lines)
        }
        WireContextRecord::Bot { bot_id, name, .. } => {
            let name = name.as_ref().unwrap_or(bot_id);
            ("bot", vec![Some(format!("botId: {bot_id}\nname: {name}"))])
        }
    };
    let body = lines.into_iter().flatten().collect::<Vec<_>>().join("\n");
    format!(
        "<context kind=\"{kind}\" id=\"{}\">\n{}\n</context>",
        escape_xml_attr(record.mention_id()),
        escape_xml_payload_tags(&body)
    )
}
