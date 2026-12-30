//! Links a composer draft holds: `goat-thread://v1/<id>`, `goat-context://v1/<kind>/<id>`, `capability:<name>`, the `app_<hex>`
//! ids of desktop chips, and the `thread:` and `app:` references of a sent message. Reads them into records and writes them for a picked row.
//!
//! A link that could name the wrong thread or app is never resolved: it stays text.

use goat2_client_markdown::{LinkTarget, classify_link};
use goat2_contracts::context::{MAX_CONTEXT_FIELD_CHARS, MAX_CONTEXT_ID_CHARS};

use super::context_serializer::{
    ComposerCapabilityKind, ComposerContextRecordInput, ComposerContextRecordKind, derived_input,
    valid_machine_id,
};
use crate::indexes::{decode_remote_machine_thread_id, decode_uri_component, encode_uri_component};

const THREAD_LINK_PREFIX: &str = "goat-thread://v1/";
const APP_LINK_PREFIX: &str = "goat-context://v1/app/";
const APP_CONTEXT_PREFIX: &str = "app_";
/// Longest app id, in UTF-8 bytes, an `app_<hex>` context id carries (`packages/shared/src/appContextId.ts`).
const APP_CONTEXT_ID_MAX_BYTES: usize = 61;

/// Shortest hash a host ends a thread id with.
const THREAD_HASH_MIN_HEX: usize = 16;

/// What a composer link points at.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum ComposerLinkTarget {
    /// `goat-context://v1/<kind>/<context id>`: names a context record by its id.
    Context { kind: String, context_id: String },
    /// `goat-thread://v1/<id>`, the id as written.
    Thread { written_id: String },
    /// `goat-context://v1/app/<app id>`, the id decoded.
    App { app_id: String },
    /// `thread:<id>` or `thread:<machine>:<id>` in a sent message.
    SentThread { thread: ThreadRef, is_bot: bool },
    /// `app:<app id>:<window id>` in a sent message.
    Window { app_id: String, window_id: String },
    /// A context link this version cannot read.
    Unreadable,
}

/// The thread a link or record names: its machine when that is another one, and its id there.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) struct ThreadRef {
    pub(super) node_id: Option<String>,
    pub(super) thread_id: String,
}

impl ThreadRef {
    /// Reads `<env>::<id>` and `goat2-remote:<node>:<id>`. The environment is how this client reaches the thread,
    /// so it does not name a machine.
    fn parse(id: &str) -> Self {
        let inner = match id.split_once("::") {
            Some((env, rest)) if !env.trim().is_empty() && !rest.trim().is_empty() => rest.trim(),
            _ => id.trim(),
        };
        match decode_remote_machine_thread_id(inner) {
            Some(remote) => Self {
                node_id: Some(remote.node_id),
                thread_id: remote.thread_id,
            },
            None => Self {
                node_id: None,
                thread_id: inner.to_owned(),
            },
        }
    }

    /// A machine id the wire refuses would leave a record that names a local thread instead.
    fn has_usable_machine(&self) -> bool {
        self.node_id.as_deref().is_none_or(valid_machine_id)
    }

    /// Leaves out the machine when it is the one the message goes to: the thread is local there.
    pub(super) fn seen_from(mut self, target_environment_id: Option<&str>) -> Self {
        if self.node_id.as_deref() == target_environment_id {
            self.node_id = None;
        }
        self
    }

    pub(super) fn of_record(record: &ComposerContextRecordInput) -> Self {
        let mut parsed = Self::parse(&record.primary_id);
        let node = record.machine_node_id.as_deref().map(str::trim);
        if let Some(node) = node.filter(|n| !n.is_empty()) {
            parsed.node_id = Some(node.to_owned());
        }
        parsed
    }
}

/// How a link becomes a context record.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) enum LinkResolution {
    /// The caller's record at this index.
    Record(usize),
    /// No caller record: what the link itself says.
    Derived(Box<ComposerContextRecordInput>),
    /// Names nothing certain. The link stays text.
    Text,
}

/// The id of a `goat-thread://v1/<id>` link (or legacy `t3-thread`), as written.
fn thread_link_id(href: &str) -> Option<String> {
    if !href.starts_with(THREAD_LINK_PREFIX) && !href.starts_with("t3-thread://v1/") {
        return None;
    }
    match classify_link(href) {
        LinkTarget::Thread { thread_id } => Some(thread_id),
        _ => None,
    }
}

fn is_app_id(id: &str) -> bool {
    !id.is_empty()
        && id.trim() == id
        && id.chars().count() <= MAX_CONTEXT_FIELD_CHARS
        && !id.chars().any(char::is_control)
}

const CONTEXT_LINK_SCHEMES: [&str; 2] = ["goat-context://", "t3-context://"];

fn parse_context_href(href: &str) -> Option<ComposerLinkTarget> {
    let rest = CONTEXT_LINK_SCHEMES
        .iter()
        .find_map(|scheme| href.strip_prefix(scheme))?
        .strip_prefix("v1/")?;
    let (kind, context_id) = rest.split_once('/')?;
    let valid_kind = kind.len() <= 40
        && kind.starts_with(|c: char| c.is_ascii_lowercase())
        && kind
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-');
    let valid_id = (1..=MAX_CONTEXT_ID_CHARS).contains(&context_id.len())
        && context_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    (valid_kind && valid_id).then(|| ComposerLinkTarget::Context {
        kind: kind.to_owned(),
        context_id: context_id.to_owned(),
    })
}

/// A link label as the title it was written from.
fn unescape_link_label(label: &str) -> String {
    let label = label.replace("&#91;", "[").replace("&#93;", "]");
    let mut out = String::with_capacity(label.len());
    let mut chars = label.chars().peekable();
    while let Some(c) = chars.next() {
        let escaped = chars.next_if(|next| c == '\\' && "\\[]*_~&".contains(*next));
        out.push(escaped.unwrap_or(c));
    }
    out
}

/// The target of a link and the name its label gives it.
pub(super) fn parse_context_link(label: &str, href: &str) -> Option<(ComposerLinkTarget, String)> {
    let target = parse_context_href(href)
        .or_else(|| parse_direct_link(label, href))
        .or_else(|| {
            let is_context = CONTEXT_LINK_SCHEMES.iter().any(|s| href.starts_with(s));
            is_context.then_some(ComposerLinkTarget::Unreadable)
        })?;
    let name = match &target {
        ComposerLinkTarget::SentThread { .. } => sent_thread_title(label)?,
        ComposerLinkTarget::App { .. } | ComposerLinkTarget::Window { .. } => {
            label.strip_prefix('@').unwrap_or(label)
        }
        _ => label,
    };
    Some((target, unescape_link_label(name)))
}

fn sent_thread_title(label: &str) -> Option<&str> {
    ["Thread:", "Bot:"]
        .iter()
        .find_map(|noun| label.strip_prefix(noun))
        .map(str::trim_start)
}

/// One part of a `thread:` or `app:` reference. The writer percent-encodes it, so `app:https://…` is no reference.
fn decode_sent_part(part: &str) -> Option<String> {
    let is_encoded = !part.contains(|c: char| c.is_whitespace() || "/?#\\".contains(c));
    decode_uri_component(part).filter(|id| is_encoded && is_app_id(id))
}

fn parse_sent_reference(label: &str, href: &str) -> Option<ComposerLinkTarget> {
    if let Some(rest) = href.strip_prefix("thread:") {
        sent_thread_title(label)?;
        let thread = match rest.split_once(':') {
            Some((node, id)) => ThreadRef {
                node_id: Some(decode_sent_part(node)?),
                thread_id: decode_sent_part(id)?,
            },
            None => ThreadRef::parse(&decode_sent_part(rest)?),
        };
        let id = thread.thread_id.as_str();
        let is_safe = !id.contains(['/', '?', '#', '\\']) && !matches!(id, "." | "..");
        let is_bot = label.starts_with("Bot:");
        return is_safe.then_some(ComposerLinkTarget::SentThread { thread, is_bot });
    }
    let rest = href
        .strip_prefix("app:")
        .filter(|_| label.starts_with('@'))?;
    Some(match rest.split_once(':') {
        Some((app, window)) => ComposerLinkTarget::Window {
            app_id: decode_sent_part(app)?,
            window_id: decode_sent_part(window)?,
        },
        None => ComposerLinkTarget::App {
            app_id: decode_sent_part(rest)?,
        },
    })
}

/// What a link destination points at, for the ones that are not a plain context id.
fn parse_direct_link(label: &str, href: &str) -> Option<ComposerLinkTarget> {
    if let Some(written_id) = thread_link_id(href) {
        return Some(ComposerLinkTarget::Thread { written_id });
    }
    if let Some(name) = href.strip_prefix("capability:") {
        let context_id = format!("capability_{name}");
        ComposerCapabilityKind::from_context_id(&context_id)?;
        let kind = "capability".to_owned();
        return Some(ComposerLinkTarget::Context { kind, context_id });
    }
    if let Some(target) = parse_sent_reference(label, href) {
        return Some(target);
    }
    let encoded = href
        .strip_prefix(APP_LINK_PREFIX)
        .or_else(|| href.strip_prefix("t3-context://v1/app/"))?;
    // Phones leave the slashes of a path unescaped.
    if encoded.contains(['?', '#', '\\']) || encoded.chars().any(char::is_whitespace) {
        return None;
    }
    let app_id = decode_uri_component(encoded)?;
    is_app_id(&app_id).then_some(ComposerLinkTarget::App { app_id })
}

/// The `app_<hex>` context id of an app, or `None` for one too long to fit (`contextIdForAppId`).
pub fn app_context_id(app_id: &str) -> Option<String> {
    let id = app_id.trim();
    (is_app_id(id) && id.len() <= APP_CONTEXT_ID_MAX_BYTES).then(|| {
        let hex: String = id.bytes().map(|byte| format!("{byte:02x}")).collect();
        format!("{APP_CONTEXT_PREFIX}{hex}")
    })
}

/// The app id an `app_<hex>` context id carries (`appIdForContextId`).
pub fn app_id_of_context_id(context_id: &str) -> Option<String> {
    let hex = context_id.strip_prefix(APP_CONTEXT_PREFIX)?.as_bytes();
    if hex.is_empty() || hex.len() % 2 != 0 || hex.len() > APP_CONTEXT_ID_MAX_BYTES * 2 {
        return None;
    }
    let digit = |b: u8| match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        _ => None,
    };
    let bytes = hex
        .chunks_exact(2)
        .map(|pair| Some(digit(pair[0])? << 4 | digit(pair[1])?))
        .collect::<Option<Vec<u8>>>()?;
    String::from_utf8(bytes).ok().filter(|id| is_app_id(id))
}

/// Whether `id` has the shape of a thread id a host makes: `thr_<hash>`, with words before the hash for forks and channels
/// (`thr_fork_<hash>`, `thr_slack_unlinked_<hash>`), `goat1-<hash>` or a UUID for imported threads. Context ids are also made
/// from counters (`thread_1`), digests, ids with replaced characters and collision suffixes, and those name no thread.
fn is_minted_thread_id(id: &str) -> bool {
    let is_hex = |s: &str| {
        s.bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    };
    if let Some(rest) = id.strip_prefix("thr_") {
        let (words, hash) = rest.rsplit_once('_').unwrap_or(("", rest));
        let words_ok = words.is_empty()
            || words
                .split('_')
                .all(|w| !w.is_empty() && w.bytes().all(|b| b.is_ascii_lowercase()));
        return words_ok && hash.len() >= THREAD_HASH_MIN_HEX && is_hex(hash);
    }
    if let Some(hash) = id.strip_prefix("goat1-") {
        return hash.len() == 32 && is_hex(hash);
    }
    let groups: Vec<&str> = id.split('-').collect();
    groups.len() == 5
        && groups
            .iter()
            .zip([8, 4, 4, 4, 12])
            .all(|(group, len)| group.len() == len && is_hex(group))
}

fn find_app_record(records: &[ComposerContextRecordInput], app_id: &str) -> Option<usize> {
    records
        .iter()
        .position(|r| r.kind == ComposerContextRecordKind::App && r.primary_id.trim() == app_id)
}

/// The caller's record of a thread. `Err` when records of several machines fit and the link names none of them.
fn find_thread_record(
    records: &[ComposerContextRecordInput],
    wanted: &ThreadRef,
    target_environment_id: Option<&str>,
) -> Result<Option<usize>, ()> {
    let same_id: Vec<(usize, Option<String>)> = records
        .iter()
        .enumerate()
        .filter(|(_, r)| r.kind == ComposerContextRecordKind::Thread)
        .map(|(idx, r)| {
            (
                idx,
                ThreadRef::of_record(r).seen_from(target_environment_id),
            )
        })
        .filter(|(_, r)| r.thread_id == wanted.thread_id)
        .map(|(idx, r)| (idx, r.node_id))
        .collect();
    if let Some((idx, _)) = same_id.iter().find(|(_, node)| *node == wanted.node_id) {
        return Ok(Some(*idx));
    }
    if wanted.node_id.is_some() {
        return Ok(None);
    }
    match same_id.split_first() {
        None => Ok(None),
        Some(((idx, node), rest)) if rest.iter().all(|(_, other)| other == node) => Ok(Some(*idx)),
        Some(_) => Err(()),
    }
}

fn resolve_thread(
    records: &[ComposerContextRecordInput],
    written_id: &str,
    label: &str,
    target_environment_id: Option<&str>,
) -> LinkResolution {
    let written = ThreadRef::parse(written_id).seen_from(target_environment_id);
    // Ids may hold percent escapes of their own, so the written id wins (`resolveThreadLinkRef`, threadLinks.ts).
    let decoded_id = decode_uri_component(written_id)
        .filter(|id| id != written_id && !id.chars().any(char::is_control));
    let decoded = decoded_id
        .as_deref()
        .map(|id| ThreadRef::parse(id).seen_from(target_environment_id));
    for candidate in std::iter::once(&written).chain(decoded.as_ref()) {
        match find_thread_record(records, candidate, target_environment_id) {
            Ok(Some(idx)) => return LinkResolution::Record(idx),
            Ok(None) => {}
            Err(()) => return LinkResolution::Text,
        }
    }
    // Without a record the written id stands, unless its escapes hide the scope or machine it names.
    let hides_scope = written.thread_id == written_id
        && decoded
            .as_ref()
            .is_some_and(|d| Some(&d.thread_id) != decoded_id.as_ref());
    let target = match decoded {
        Some(decoded) if hides_scope => decoded,
        _ => written,
    };
    derived_thread(target, label)
}

fn derived(record: ComposerContextRecordInput, label: &str) -> LinkResolution {
    LinkResolution::Derived(Box::new(ComposerContextRecordInput {
        label: Some(label.to_owned()),
        ..record
    }))
}

fn derived_thread(thread: ThreadRef, label: &str) -> LinkResolution {
    if !thread.has_usable_machine() {
        return LinkResolution::Text;
    }
    let mention_id = format!("thread_{}", thread.thread_id);
    let record = derived_input(
        ComposerContextRecordKind::Thread,
        thread.thread_id,
        mention_id,
    );
    derived(
        ComposerContextRecordInput {
            machine_node_id: thread.node_id,
            ..record
        },
        label,
    )
}

fn resolve_app(
    records: &[ComposerContextRecordInput],
    app_id: &str,
    mention_id: String,
    label: &str,
) -> LinkResolution {
    if let Some(idx) = find_app_record(records, app_id) {
        return LinkResolution::Record(idx);
    }
    let record = derived_input(
        ComposerContextRecordKind::App,
        app_id.to_owned(),
        mention_id,
    );
    derived(record, label.strip_prefix('@').unwrap_or(label))
}

fn resolve_window(
    records: &[ComposerContextRecordInput],
    app_id: &str,
    window_id: &str,
    label: &str,
) -> LinkResolution {
    let known = records.iter().position(|r| {
        r.kind == ComposerContextRecordKind::Window
            && r.primary_id.trim() == window_id
            && r.secondary_id.as_deref().map(str::trim) == Some(app_id)
    });
    if let Some(idx) = known {
        return LinkResolution::Record(idx);
    }
    let (app_name, title) = label.split_once(" · ").unwrap_or((label, ""));
    let mention_id = format!("window_{app_id}:{window_id}");
    let record = derived_input(
        ComposerContextRecordKind::Window,
        window_id.to_owned(),
        mention_id,
    );
    derived(
        ComposerContextRecordInput {
            secondary_id: Some(app_id.to_owned()),
            secondary_label: Some(app_name.to_owned()),
            ..record
        },
        title,
    )
}

/// Finds the record a link stands for: the caller's own by context id, then by the thread or app it names, then one
/// read from the link itself.
pub(super) fn resolve_link(
    target: &ComposerLinkTarget,
    label: &str,
    records: &[ComposerContextRecordInput],
    target_environment_id: Option<&str>,
) -> LinkResolution {
    match target {
        ComposerLinkTarget::Thread { written_id } => {
            resolve_thread(records, written_id, label, target_environment_id)
        }
        ComposerLinkTarget::SentThread { thread, .. } => {
            let thread = thread.clone().seen_from(target_environment_id);
            match find_thread_record(records, &thread, target_environment_id) {
                Ok(Some(idx)) => LinkResolution::Record(idx),
                Ok(None) => derived_thread(thread, label),
                Err(()) => LinkResolution::Text,
            }
        }
        ComposerLinkTarget::App { app_id } => {
            resolve_app(records, app_id, format!("app_{app_id}"), label)
        }
        ComposerLinkTarget::Window { app_id, window_id } => {
            resolve_window(records, app_id, window_id, label)
        }
        ComposerLinkTarget::Unreadable => LinkResolution::Text,
        ComposerLinkTarget::Context { kind, context_id } => {
            if let Some(idx) = records.iter().position(|r| r.mention_id == *context_id) {
                return LinkResolution::Record(idx);
            }
            match kind.as_str() {
                "app" | "capability" => {
                    if let Some(app_id) = app_id_of_context_id(context_id) {
                        return resolve_app(records, &app_id, context_id.clone(), label);
                    }
                    // An app without a dot in its id ("firefox"). `app_…` is a context id whose record is gone.
                    if kind == "app" && !context_id.starts_with(APP_CONTEXT_PREFIX) {
                        let mention_id = format!("app_{context_id}");
                        return resolve_app(records, context_id, mention_id, label);
                    }
                    LinkResolution::Text
                }
                "thread" => match context_id.strip_prefix("thread_") {
                    Some(id) if is_minted_thread_id(id) => {
                        resolve_thread(records, id, label, target_environment_id)
                    }
                    _ => LinkResolution::Text,
                },
                _ => LinkResolution::Text,
            }
        }
    }
}

/// The id to search threads by when a mention query is a pasted thread link.
pub(super) fn thread_link_query(query: &str) -> Option<String> {
    thread_link_id(query.trim()).map(|id| ThreadRef::parse(&id).thread_id)
}

fn link_label(label: &str, fallback: &str) -> String {
    let cleaned = label.replace(['[', ']', '\\'], " ");
    let cleaned = cleaned.split_whitespace().collect::<Vec<_>>().join(" ");
    if cleaned.is_empty() {
        fallback.to_owned()
    } else {
        cleaned
    }
}

/// Writes `[Title](goat-thread://v1/<id>)` for a picked thread (`formatThreadLink`, threadLinks.ts), or `None` for an id no
/// link can hold.
pub fn serialize_composer_thread_link(title: &str, thread_id: &str) -> Option<String> {
    let id = thread_id.trim();
    if id.contains(['<', '>']) {
        return None;
    }
    let href = format!("{THREAD_LINK_PREFIX}{id}");
    thread_link_id(&href)?;
    let label = link_label(title, id);
    Some(if id.contains(['(', ')']) {
        format!("[{label}](<{href}>)")
    } else {
        format!("[{label}]({href})")
    })
}

/// Percent-encodes one part of a link destination. Parentheses too, which would end the link early.
pub(super) fn encode_link_part(part: &str) -> String {
    encode_uri_component(part)
        .replace('(', "%28")
        .replace(')', "%29")
}

/// Writes `[Name](goat-context://v1/app/<app id>)` for a picked app, or `None` for an empty or unprintable id.
pub fn serialize_composer_app_link(name: &str, app_id: &str) -> Option<String> {
    let id = app_id.trim();
    if !is_app_id(id) {
        return None;
    }
    let mut encoded = encode_link_part(id);
    if encoded.starts_with(APP_CONTEXT_PREFIX) {
        // Keeps an app whose own id starts with "app_" apart from an `app_<hex>` context id.
        encoded = encoded.replacen('_', "%5F", 1);
    }
    Some(format!(
        "[{}]({APP_LINK_PREFIX}{encoded})",
        link_label(name, id)
    ))
}
