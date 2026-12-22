//! R-20D (Parts 1 & 2): Canonical Composer `$`, `@`, `/`, `#` Trigger Parser (UTF-16 safe),
//! mention category/capability helpers, typed `/slash` catalog builder & send-intercept router,
//! clean token replacement, and file link serializer.
//!
//! Mirrors Desktop (`packages/goat2-client/src/shared/composerTrigger.ts`,
//! `apps/web/src/composer/composerTriggerEngine.ts`, `mentionSections.ts`) and RN
//! (`apps/mobile/src/features/threads/composerTriggerParity.ts`,
//! `use-composer-command-menu.ts`, `goatBotComposerTriggers.ts`).

use serde::{Deserialize, Serialize};

use super::context_links::thread_link_query;

const MENTION_MULTI_TOKEN_MAX_CHARS: usize = 32;
const MENTION_MULTI_TOKEN_MAX_SPACES: usize = 2;
/// Longest `@` token without spaces that may hold an app id or a thread link.
const MENTION_ID_TOKEN_MAX_CHARS: usize = 512;

/// Active trigger sigil kind detected at the caret.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerTriggerKind {
    Mention,
    Skill,
    SlashCommand,
    PullRequest,
}

/// Optional explicit `@<prefix>:` category filter.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum MentionPrefixKind {
    Capability,
    Skill,
    App,
    Window,
    File,
    Thread,
    Tab,
}

/// Composer surface hosting the input (gates `/side`, `/btw`, `/fork`, `/clear`, `#`, and Bot Chat commands).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerSurface {
    Thread,
    SideChat,
    NewTask,
    BotChat,
}

/// Parsed `@` mention query with optional category prefix.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ParsedMentionQuery {
    pub prefix: Option<MentionPrefixKind>,
    pub query: String,
    pub raw_query: String,
}

/// Active composer trigger match with UTF-8 and UTF-16 ranges (for Swift `NSString` & Kotlin `CharSequence`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerTriggerMatch {
    pub kind: ComposerTriggerKind,
    /// Normalized query after optional `@<prefix>:`, leading `/`, `$`, or `#`.
    pub query: String,
    /// Raw text after the sigil (`@`, `$`, `/`, or `#`).
    pub raw_query: String,
    pub mention_prefix: Option<MentionPrefixKind>,
    /// True when the trigger starts at offset 0 of the draft (`range_start_utf16 == 0`).
    pub at_message_start: bool,
    pub range_start_utf8: u32,
    pub range_end_utf8: u32,
    pub range_start_utf16: u32,
    pub range_end_utf16: u32,
}

/// Result of replacing a trigger span in the draft.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TokenReplacement {
    pub text: String,
    pub cursor_utf16: u32,
}

/// Bare `@` category drill-down row (`@skill:`, `@app:`, `@file:`, `@thread:`, optional `@tab:`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct MentionCategoryItem {
    pub id: String,
    pub prefix: MentionPrefixKind,
    pub insert_prefix: String,
    pub label: String,
    pub description: String,
}

/// Provider-supplied slash command descriptor from `HostFrame::Providers`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ProviderSlashCommandInput {
    pub name: String,
    pub description: String,
}

/// Skill entry surfaced as `/skill:<name>` in the `/` menu (and `$<name>` on insert).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SlashSkillInput {
    pub name: String,
    pub display_name: Option<String>,
    pub description: String,
    pub aliases: Vec<String>,
}

/// Gate flags controlling which built-in and provider slash commands appear or execute.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerSlashContext {
    pub surface: ComposerSurface,
    pub has_thread: bool,
    pub at_message_start: bool,
    pub can_open_model: bool,
    pub can_open_status: bool,
    pub offers_board: bool,
    pub allow_interaction_mode: bool,
    pub provider_offers_plan: bool,
    pub offers_side_chat: bool,
    pub offers_fork: bool,
    pub reserves_fork: bool,
    pub offers_clear: bool,
    pub offers_usage_limits: bool,
    pub has_compactable_conversation: bool,
    pub provider_driver: Option<String>,
    pub provider_commands: Vec<ProviderSlashCommandInput>,
    pub skills: Vec<SlashSkillInput>,
}

/// Action kind carried by a `/` menu item.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ComposerSlashActionKind {
    OpenModelPicker,
    OpenStatus,
    OpenBoard,
    SetPlanMode,
    SetDefaultMode,
    Fork,
    Clear,
    OpenUsageLimits,
    InsertText,
    InsertSkill,
}

/// One ranked row in the `/` slash command menu.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ComposerSlashMenuItem {
    pub id: String,
    pub section: String,
    pub name: String,
    pub label: String,
    pub description: String,
    pub action: ComposerSlashActionKind,
    /// Replacement text when `action` is `InsertText` or `InsertSkill` (without trailing space;
    /// caller passes `append_space = true` to [`replace_trigger_range_cleanly`]).
    pub insert_text: Option<String>,
    pub is_provider_command: bool,
}

/// Typed send-intercept routing decision for submitted composer text.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ComposerSlashRoute {
    PassThrough {
        text: String,
    },
    OpenSideChat {
        prompt: String,
    },
    OpenModelPicker {
        query: String,
    },
    OpenStatus,
    OpenBoard,
    SetPlanMode,
    SetDefaultMode,
    ForkThread,
    ClearSession,
    OpenUsageLimits,
    ProviderCommand {
        name: String,
        args: String,
        raw_text: String,
    },
}

/// Returns `true` for Unicode Currency_Symbol (`\p{Sc}`), matching JS `/^\p{Sc}/u`.
fn is_currency_symbol(ch: char) -> bool {
    matches!(
        ch,
        '$' | '\u{00A2}'..='\u{00A5}'
            | '\u{058F}'
            | '\u{060B}'
            | '\u{07FE}'..='\u{07FF}'
            | '\u{09F2}'..='\u{09F3}'
            | '\u{09FB}'
            | '\u{0AF1}'
            | '\u{0BF9}'
            | '\u{0E3F}'
            | '\u{17DB}'
            | '\u{20A0}'..='\u{20C0}'
            | '\u{A838}'
            | '\u{FDFC}'
            | '\u{FE69}'
            | '\u{FF04}'
            | '\u{FFE0}'..='\u{FFE1}'
            | '\u{FFE5}'..='\u{FFE6}'
            | '\u{11FDD}'..='\u{11FE0}'
            | '\u{1E2FF}'
            | '\u{1ECB0}'
    )
}

/// Returns `true` for common Unicode Open_Punctuation (`\p{Ps}`) allowed before `#` PR triggers.
fn is_open_punctuation(ch: char) -> bool {
    matches!(
        ch,
        '(' | '['
            | '{'
            | '\u{FF08}'
            | '\u{FF3B}'
            | '\u{FF5B}'
            | '\u{3008}'
            | '\u{300A}'
            | '\u{300C}'
            | '\u{300E}'
            | '\u{3010}'
            | '\u{3014}'
            | '\u{3016}'
            | '\u{3018}'
            | '\u{301A}'
    )
}

fn is_shared_whitespace(ch: char) -> bool {
    matches!(ch, ' ' | '\n' | '\t' | '\r')
}

fn is_trigger_boundary_before(text: &str, utf8_idx: usize) -> bool {
    if utf8_idx == 0 {
        return true;
    }
    text[..utf8_idx]
        .chars()
        .next_back()
        .is_some_and(|ch| matches!(ch, ' ' | '\t' | '\n' | '\r' | '('))
}

fn is_path_word(text: &str, word_start: usize, cursor_utf8: usize) -> bool {
    let mut word_end = cursor_utf8;
    for (rel, ch) in text[cursor_utf8..].char_indices() {
        if is_shared_whitespace(ch) {
            word_end = cursor_utf8 + rel;
            break;
        }
        word_end = cursor_utf8 + rel + ch.len_utf8();
    }
    let after_first = word_start + text[word_start..].chars().next().map_or(0, char::len_utf8);
    text[after_first..word_end].contains(['/', '\\'])
}

/// Exact linear-time port of `isCurrencyAmountQuery` (`composerTrigger.ts:96-114`):
/// matches `^\.?[0-9][0-9,._]*(?:[kKmMbBtT]|[eE][0-9]+)?[.,;:!?)]*$`.
pub fn is_currency_amount_query(query: &str) -> bool {
    let bytes = query.as_bytes();
    if bytes.is_empty() {
        return false;
    }
    let mut at = usize::from(bytes[0] == b'.');
    if at >= bytes.len() || !bytes[at].is_ascii_digit() {
        return false;
    }
    at += 1;
    while at < bytes.len() && matches!(bytes[at], b'0'..=b'9' | b',' | b'.' | b'_') {
        at += 1;
    }
    let amount_end = at;

    let mut punct_start = bytes.len();
    while punct_start > 0
        && matches!(
            bytes[punct_start - 1],
            b'.' | b',' | b';' | b':' | b'!' | b'?' | b')'
        )
    {
        punct_start -= 1;
    }
    if punct_start <= amount_end {
        return true;
    }
    let suffix = bytes[amount_end];
    if matches!(
        suffix,
        b'k' | b'K' | b'm' | b'M' | b'b' | b'B' | b't' | b'T'
    ) {
        return amount_end + 1 >= punct_start;
    }
    if suffix != b'e' && suffix != b'E' {
        return false;
    }
    let mut exp_end = amount_end + 1;
    while exp_end < bytes.len() && bytes[exp_end].is_ascii_digit() {
        exp_end += 1;
    }
    exp_end > amount_end + 1 && exp_end >= punct_start
}

/// Parses an `@` mention's raw query for an explicit category prefix (`@file:`, `@skill:`,
/// `@app:`, `@window:`, `@thread:`, `@tab:`, `@capability:`). A thread link, with or without `@thread:`, becomes a
/// thread query for its id.
pub fn parse_mention_query(raw_query: &str) -> ParsedMentionQuery {
    let trimmed_start = raw_query.trim_start();
    if let Some((head, tail)) = trimmed_start.split_once(':')
        && !head.is_empty()
        && head.bytes().all(|b| b.is_ascii_alphabetic())
    {
        let mapped = match head.to_ascii_lowercase().as_str() {
            "capability" | "capabilities" => Some(MentionPrefixKind::Capability),
            "skill" | "skills" => Some(MentionPrefixKind::Skill),
            "app" | "apps" => Some(MentionPrefixKind::App),
            "window" | "windows" => Some(MentionPrefixKind::Window),
            "file" | "files" => Some(MentionPrefixKind::File),
            "thread" | "threads" => Some(MentionPrefixKind::Thread),
            "tab" | "tabs" => Some(MentionPrefixKind::Tab),
            _ => None,
        };
        if let Some(prefix) = mapped {
            let query = tail.trim_start();
            let linked = (prefix == MentionPrefixKind::Thread)
                .then(|| thread_link_query(query))
                .flatten();
            return ParsedMentionQuery {
                prefix: Some(prefix),
                query: linked.unwrap_or_else(|| query.to_owned()),
                raw_query: raw_query.to_owned(),
            };
        }
    }
    if let Some(query) = thread_link_query(trimmed_start) {
        return ParsedMentionQuery {
            prefix: Some(MentionPrefixKind::Thread),
            query,
            raw_query: raw_query.to_owned(),
        };
    }
    ParsedMentionQuery {
        prefix: None,
        query: trimmed_start.to_owned(),
        raw_query: raw_query.to_owned(),
    }
}

/// Bare `@` MUST NOT fetch CUA apps. Returns `true` only on `@app:`, `@window:`, or non-empty
/// unprefixed `@q` (`mentionSections.ts:78-87`).
pub fn should_fetch_computer_use_targets(raw_query: &str) -> bool {
    let parsed = parse_mention_query(raw_query);
    if matches!(
        parsed.prefix,
        Some(MentionPrefixKind::App | MentionPrefixKind::Window)
    ) {
        return true;
    }
    if parsed.prefix.is_some() {
        return false;
    }
    !parsed.query.trim().is_empty()
}

/// Canonical bare `@` category rows (matching Desktop `BARE_AT_CATEGORY_ROWS` and RN
/// `MOBILE_BARE_AT_CATEGORIES`).
pub fn bare_at_categories(include_tab: bool) -> Vec<MentionCategoryItem> {
    let mut rows = vec![
        MentionCategoryItem {
            id: "category:skill".to_owned(),
            prefix: MentionPrefixKind::Skill,
            insert_prefix: "@skill:".to_owned(),
            label: "Skills".to_owned(),
            description: "Browse available skills".to_owned(),
        },
        MentionCategoryItem {
            id: "category:app".to_owned(),
            prefix: MentionPrefixKind::App,
            insert_prefix: "@app:".to_owned(),
            label: "Apps".to_owned(),
            description: "Mention a running application".to_owned(),
        },
        MentionCategoryItem {
            id: "category:file".to_owned(),
            prefix: MentionPrefixKind::File,
            insert_prefix: "@file:".to_owned(),
            label: "Files".to_owned(),
            description: "Search files and folders in this workspace".to_owned(),
        },
        MentionCategoryItem {
            id: "category:thread".to_owned(),
            prefix: MentionPrefixKind::Thread,
            insert_prefix: "@thread:".to_owned(),
            label: "Threads".to_owned(),
            description: "Reference another conversation thread".to_owned(),
        },
    ];
    if include_tab {
        rows.push(MentionCategoryItem {
            id: "category:tab".to_owned(),
            prefix: MentionPrefixKind::Tab,
            insert_prefix: "@tab:".to_owned(),
            label: "Tabs".to_owned(),
            description: "Reference an open browser tab".to_owned(),
        });
    }
    rows
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FenceContainer {
    Quote,
    List { indent: usize },
}

fn strip_container_prefixes(
    bytes: &[u8],
    line_start: usize,
    line_end: usize,
) -> (usize, Vec<FenceContainer>) {
    let mut p = line_start;
    let mut containers = Vec::new();
    while p < line_end {
        let mut s = p;
        let mut spaces = 0usize;
        while s < line_end && bytes[s] == b' ' && spaces < 3 {
            s += 1;
            spaces += 1;
        }
        if s < line_end && bytes[s] == b'>' {
            containers.push(FenceContainer::Quote);
            p = s + 1;
            if p < line_end && matches!(bytes[p], b' ' | b'\t') {
                p += 1;
            }
            continue;
        }
        if s + 1 < line_end
            && matches!(bytes[s], b'-' | b'*' | b'+')
            && matches!(bytes[s + 1], b' ' | b'\t')
        {
            containers.push(FenceContainer::List { indent: s + 2 - p });
            p = s + 2;
            continue;
        }
        if s < line_end && bytes[s].is_ascii_digit() {
            let mut d = s;
            while d < line_end && d - s < 9 && bytes[d].is_ascii_digit() {
                d += 1;
            }
            if d + 1 < line_end
                && matches!(bytes[d], b'.' | b')')
                && matches!(bytes[d + 1], b' ' | b'\t')
            {
                containers.push(FenceContainer::List { indent: d + 2 - p });
                p = d + 2;
                continue;
            }
        }
        p = s;
        break;
    }
    (p, containers)
}

/// Returns content offset when `line` remains inside all enclosing `containers`, or `None` when
/// any enclosing quote or list item ended (`composerMarkdownCodeContext.ts:53-81`).
fn fence_content_start(
    bytes: &[u8],
    start: usize,
    end: usize,
    containers: &[FenceContainer],
) -> Option<usize> {
    let mut p = start;
    for (idx, container) in containers.iter().enumerate() {
        match *container {
            FenceContainer::List { indent } => {
                let mut spaces = 0usize;
                while p < end && bytes[p] == b' ' && spaces < indent {
                    p += 1;
                    spaces += 1;
                }
                if spaces < indent {
                    let tail_blank = bytes[p..end]
                        .iter()
                        .all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                    if tail_blank {
                        let has_inner_quote = containers[idx + 1..]
                            .iter()
                            .any(|c| matches!(c, FenceContainer::Quote));
                        return (!has_inner_quote).then_some(end);
                    }
                    return None;
                }
            }
            FenceContainer::Quote => {
                let mut spaces = 0usize;
                while p < end && bytes[p] == b' ' && spaces < 3 {
                    p += 1;
                    spaces += 1;
                }
                if bytes.get(p) != Some(&b'>') {
                    return None;
                }
                p += 1;
                if p < end && matches!(bytes[p], b' ' | b'\t') {
                    p += 1;
                }
            }
        }
    }
    let content = p;
    while p < end && bytes[p] == b' ' && p - content < 3 {
        p += 1;
    }
    Some(p)
}

/// CommonMark-compliant code context detector (fenced blocks inside blockquotes/lists + inline
/// backtick spans + blank-line paragraph break reset), taking UTF-16 caret coordinates.
pub fn is_cursor_in_markdown_code_context(text: &str, cursor_utf16: u32) -> bool {
    let cursor = utf16_to_utf8_clamped(text, cursor_utf16 as usize);
    if cursor == 0 {
        return false;
    }
    let bytes = text.as_bytes();
    let mut fence_char: Option<u8> = None;
    let mut fence_len = 0usize;
    let mut fence_containers: Vec<FenceContainer> = Vec::new();
    let mut inline_ticks = 0usize;
    let mut i = 0usize;

    while i < cursor {
        let at_line_start = i == 0 || bytes[i - 1] == b'\n';
        if at_line_start {
            let line_end = text[i..].find('\n').map_or(text.len(), |off| i + off);
            if fence_char.is_none() && inline_ticks > 0 && i > 0 {
                let is_blank = bytes[i..line_end]
                    .iter()
                    .all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                if is_blank && line_end < cursor {
                    inline_ticks = 0;
                    i = line_end + 1;
                    continue;
                }
            }
            if inline_ticks == 0 {
                let mut p = fence_char
                    .and_then(|_| fence_content_start(bytes, i, line_end, &fence_containers));
                if p.is_none() {
                    fence_char = None;
                    fence_len = 0;
                    let (pos, containers) = strip_container_prefixes(bytes, i, line_end);
                    fence_containers = containers;
                    p = Some(pos);
                }
                let p = p.unwrap_or(line_end);
                if let Some(fc) = fence_char {
                    if bytes.get(p) == Some(&fc) {
                        let mut run = 0usize;
                        while p + run < line_end && bytes[p + run] == fc {
                            run += 1;
                        }
                        let tail_blank = bytes[p + run..line_end]
                            .iter()
                            .all(|b| matches!(b, b' ' | b'\t' | b'\r'));
                        if run >= fence_len && tail_blank {
                            if line_end >= cursor {
                                return true;
                            }
                            fence_char = None;
                            fence_len = 0;
                            fence_containers.clear();
                            i = line_end + 1;
                            continue;
                        }
                    }
                    if line_end >= cursor {
                        return true;
                    }
                    i = line_end + 1;
                    continue;
                } else if let Some(&marker @ (b'`' | b'~')) = bytes.get(p) {
                    let mut run = 0usize;
                    while p + run < line_end && bytes[p + run] == marker {
                        run += 1;
                    }
                    if run >= 3 {
                        let has_backtick_in_info =
                            marker == b'`' && bytes[p + run..line_end].contains(&b'`');
                        if !has_backtick_in_info {
                            fence_char = Some(marker);
                            fence_len = run;
                            if line_end >= cursor {
                                return true;
                            }
                            i = line_end + 1;
                            continue;
                        }
                    }
                }
            }
        }

        let b = bytes[i];
        if inline_ticks == 0 {
            if b == b'\\' && i + 1 < cursor {
                let next_char_len = text[i + 1..].chars().next().map_or(1, char::len_utf8);
                i = (i + 1 + next_char_len).min(cursor);
                continue;
            }
            if b == b'`' {
                let mut run = 0usize;
                while i + run < cursor && bytes[i + run] == b'`' {
                    run += 1;
                }
                inline_ticks = run;
                i += run;
                continue;
            }
        } else if b == b'`' {
            let mut run = 0usize;
            while i + run < cursor && bytes[i + run] == b'`' {
                run += 1;
            }
            if run == inline_ticks {
                inline_ticks = 0;
            }
            i += run;
            continue;
        }
        i += 1;
    }

    fence_char.is_some() || inline_ticks > 0
}

fn build_trigger_match(
    text: &str,
    kind: ComposerTriggerKind,
    query: String,
    raw_query: String,
    mention_prefix: Option<MentionPrefixKind>,
    start_utf8: usize,
    end_utf8: usize,
) -> ComposerTriggerMatch {
    let start_utf16 = utf8_to_utf16(&text[..start_utf8]) as u32;
    let end_utf16 = utf8_to_utf16(&text[..end_utf8]) as u32;
    ComposerTriggerMatch {
        kind,
        query,
        raw_query,
        mention_prefix,
        at_message_start: start_utf16 == 0,
        range_start_utf8: start_utf8 as u32,
        range_end_utf8: end_utf8 as u32,
        range_start_utf16: start_utf16,
        range_end_utf16: end_utf16,
    }
}

/// The byte offset of an `@` whose token up to `cursor` has no spaces and holds an app, window or thread query. App ids and
/// thread links run past the window for plain `@` text.
fn long_id_mention_start(text: &str, cursor: usize) -> Option<usize> {
    let mut token_start = 0usize;
    for (scanned, (idx, ch)) in text[..cursor].char_indices().rev().enumerate() {
        if is_shared_whitespace(ch) {
            token_start = idx + ch.len_utf8();
            break;
        }
        if scanned > MENTION_ID_TOKEN_MAX_CHARS {
            return None;
        }
    }
    let token = &text[token_start..cursor];
    let at = if token.starts_with('@') {
        0
    } else {
        token.find("(@")? + 1
    };
    let is_id_query = matches!(
        parse_mention_query(&token[at + 1..]).prefix,
        Some(MentionPrefixKind::App | MentionPrefixKind::Window | MentionPrefixKind::Thread)
    );
    is_id_query.then_some(token_start + at)
}

/// Detects an active `@`, `$`, `/`, or `#` composer trigger ending at `cursor_utf16`.
///
/// Matches Desktop `composerTriggerEngine.ts:61-130` and RN `composerTriggerParity.ts:351-426`
/// (with `#` suppressed when `surface == ComposerSurface::BotChat`).
pub fn detect_composer_trigger(
    text: &str,
    cursor_utf16: u32,
    surface: ComposerSurface,
) -> Option<ComposerTriggerMatch> {
    let cursor = utf16_to_utf8_clamped(text, cursor_utf16 as usize);
    if cursor == 0 {
        return None;
    }
    if is_cursor_in_markdown_code_context(text, cursor_utf16) {
        return None;
    }

    // 1. `@` mention trigger (bounded multi-token up to 32 chars & 2 single spaces).
    let mut chars_scanned = 0usize;
    let mut spaces_seen = 0usize;
    let mut prev_was_space = false;
    for (idx, ch) in text[..cursor].char_indices().rev() {
        chars_scanned += 1;
        if chars_scanned > MENTION_MULTI_TOKEN_MAX_CHARS + 1 {
            break;
        }
        if matches!(ch, '\n' | '\r' | '\t') {
            break;
        }
        if ch == ' ' {
            if prev_was_space {
                break;
            }
            spaces_seen += 1;
            if spaces_seen > MENTION_MULTI_TOKEN_MAX_SPACES {
                break;
            }
            prev_was_space = true;
            continue;
        }
        prev_was_space = false;
        if ch == '@' && is_trigger_boundary_before(text, idx) {
            let raw_query = &text[idx + 1..cursor];
            if !raw_query.contains("  ") {
                let parsed = parse_mention_query(raw_query);
                return Some(build_trigger_match(
                    text,
                    ComposerTriggerKind::Mention,
                    parsed.query,
                    raw_query.to_owned(),
                    parsed.prefix,
                    idx,
                    cursor,
                ));
            }
            break;
        }
    }

    if let Some(idx) = long_id_mention_start(text, cursor) {
        let raw_query = &text[idx + 1..cursor];
        let parsed = parse_mention_query(raw_query);
        return Some(build_trigger_match(
            text,
            ComposerTriggerKind::Mention,
            parsed.query,
            raw_query.to_owned(),
            parsed.prefix,
            idx,
            cursor,
        ));
    }

    // 2. `$` (any Unicode `\p{Sc}`) skill trigger with currency guard & `(` boundary.
    let mut skill_tok_start = 0usize;
    for (idx, ch) in text[..cursor].char_indices().rev() {
        if matches!(ch, ' ' | '\t' | '\n' | '\r' | '(') {
            skill_tok_start = idx + ch.len_utf8();
            break;
        }
    }
    let skill_token = &text[skill_tok_start..cursor];
    if let Some(first_ch) = skill_token.chars().next()
        && is_currency_symbol(first_ch)
        && is_trigger_boundary_before(text, skill_tok_start)
    {
        let query = &skill_token[first_ch.len_utf8()..];
        if is_currency_amount_query(query) {
            return None;
        }
        if let Some(q_first) = query.chars().next()
            && !(q_first.is_alphabetic() || q_first == '_')
        {
            return None;
        }
        return Some(build_trigger_match(
            text,
            ComposerTriggerKind::Skill,
            query.to_owned(),
            query.to_owned(),
            None,
            skill_tok_start,
            cursor,
        ));
    }

    // 3. `/` slash command and `#` pull-request trigger on whitespace-delimited token.
    let mut ws_tok_start = 0usize;
    for (idx, ch) in text[..cursor].char_indices().rev() {
        if is_shared_whitespace(ch) {
            ws_tok_start = idx + ch.len_utf8();
            break;
        }
    }
    let ws_token = &text[ws_tok_start..cursor];
    if let Some(slash_query) = ws_token.strip_prefix('/') {
        if is_path_word(text, ws_tok_start, cursor) {
            return None;
        }
        return Some(build_trigger_match(
            text,
            ComposerTriggerKind::SlashCommand,
            slash_query.to_owned(),
            slash_query.to_owned(),
            None,
            ws_tok_start,
            cursor,
        ));
    }

    if surface != ComposerSurface::BotChat
        && let Some(first_ch) = ws_token.chars().next()
        && first_ch != '@'
        && !is_currency_symbol(first_ch)
        && let Some(hash_pos) = ws_token.rfind('#')
    {
        let before_hash_ok = hash_pos == 0
            || ws_token[..hash_pos]
                .chars()
                .next_back()
                .is_some_and(is_open_punctuation);
        if before_hash_ok {
            let pr_query = &ws_token[hash_pos + 1..];
            let valid_pr = pr_query.is_empty()
                || (pr_query.chars().next().is_some_and(|c| c.is_alphanumeric())
                    && pr_query
                        .chars()
                        .all(|c| c.is_alphanumeric() || c == '_' || c == '-'));
            if valid_pr {
                let start = ws_tok_start + hash_pos;
                return Some(build_trigger_match(
                    text,
                    ComposerTriggerKind::PullRequest,
                    pr_query.to_owned(),
                    pr_query.to_owned(),
                    None,
                    start,
                    cursor,
                ));
            }
        }
    }

    None
}

/// Replaces `[range_start_utf16..range_end_utf16]` with `insertion`, optionally appending a single
/// trailing space and swallowing one existing trailing space to prevent double spaces.
pub fn replace_trigger_range_cleanly(
    text: &str,
    range_start_utf16: u32,
    range_end_utf16: u32,
    insertion: &str,
    append_space: bool,
    swallow_trailing_space: bool,
) -> TokenReplacement {
    let start_utf8 = utf16_to_utf8_clamped(text, range_start_utf16 as usize);
    let end_utf8 = utf16_to_utf8_clamped(text, range_end_utf16 as usize).max(start_utf8);
    let swallow_end = if swallow_trailing_space && text.as_bytes().get(end_utf8) == Some(&b' ') {
        end_utf8 + 1
    } else {
        end_utf8
    };

    let mut out = String::with_capacity(text.len() + insertion.len() + 1);
    out.push_str(&text[..start_utf8]);
    out.push_str(insertion);
    if append_space {
        out.push(' ');
    }
    let new_cursor_utf16 = utf8_to_utf16(&out) as u32;
    out.push_str(&text[swallow_end..]);
    TokenReplacement {
        text: out,
        cursor_utf16: new_cursor_utf16,
    }
}

/// Serializes a workspace file path into a canonical composer Markdown link
/// (`[escaped_basename](encoded_path)`), matching `packages/goat2-client/src/shared/composerTrigger.ts`.
pub fn serialize_composer_file_link(path: &str) -> String {
    let basename = match path.rfind(['/', '\\']) {
        Some(idx) => &path[idx + 1..],
        None => path,
    };
    let mut label = String::with_capacity(basename.len());
    for ch in basename.chars() {
        match ch {
            '[' => label.push_str("&#91;"),
            ']' => label.push_str("&#93;"),
            '\\' | '*' | '_' | '~' | '&' => {
                label.push('\\');
                label.push(ch);
            }
            _ => label.push(ch),
        }
    }

    let mut dest = String::with_capacity(path.len());
    for b in path.bytes() {
        let keep = b.is_ascii_alphanumeric()
            || matches!(
                b,
                b';' | b','
                    | b'/'
                    | b':'
                    | b'@'
                    | b'='
                    | b'+'
                    | b'$'
                    | b'-'
                    | b'_'
                    | b'.'
                    | b'!'
                    | b'~'
                    | b'*'
                    | b'\''
            );
        if keep {
            dest.push(b as char);
        } else {
            dest.push('%');
            dest.push(HEX_UPPER[(b >> 4) as usize] as char);
            dest.push(HEX_UPPER[(b & 0x0f) as usize] as char);
        }
    }

    let is_rooted = path.starts_with('/')
        || path.starts_with('\\')
        || (path.len() >= 3
            && path.as_bytes()[0].is_ascii_alphabetic()
            && path.as_bytes()[1] == b':'
            && matches!(path.as_bytes()[2], b'/' | b'\\'));
    let needs_dot_slash = !path.is_empty()
        && !is_rooted
        && (has_uri_scheme_prefix(path) || is_unrecognized_bare_filename(path));
    let prefix = if needs_dot_slash { "./" } else { "" };
    format!("[{label}]({prefix}{dest})")
}

const HEX_UPPER: &[u8; 16] = b"0123456789ABCDEF";

const EXTENSIONLESS_FILE_NAMES: &[&str] = &[
    "Makefile",
    "makefile",
    "GNUmakefile",
    "Dockerfile",
    "Containerfile",
    "Justfile",
    "justfile",
    "Rakefile",
    "Gemfile",
    "Procfile",
    "Brewfile",
    "Caddyfile",
    "Vagrantfile",
    "Jenkinsfile",
    "Podfile",
    "Fastfile",
    "BUILD",
    "WORKSPACE",
    "LICENSE",
    "LICENCE",
    "COPYING",
    "NOTICE",
    "AUTHORS",
    "CONTRIBUTORS",
    "CHANGELOG",
    "README",
    "CODEOWNERS",
];

fn is_unrecognized_bare_filename(path: &str) -> bool {
    if path.contains('/') || path.contains('\\') {
        return false;
    }
    if EXTENSIONLESS_FILE_NAMES.contains(&path) {
        return false;
    }
    // A bare relative filename needs a non-empty extension (`name.ext`, not `.gitignore` or `TODO`).
    match path.rfind('.') {
        Some(dot) if dot > 0 && dot + 1 < path.len() => path.contains('@'),
        _ => true,
    }
}

fn has_uri_scheme_prefix(path: &str) -> bool {
    let Some(colon) = path.find(':') else {
        return false;
    };
    let prefix = &path[..colon];
    let mut bytes = prefix.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    first.is_ascii_alphabetic()
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'+' | b'.' | b'-'))
}

pub(crate) fn utf8_to_utf16(slice: &str) -> usize {
    slice.chars().map(char::len_utf16).sum()
}

pub(crate) fn utf16_to_utf8_clamped(text: &str, target_utf16: usize) -> usize {
    let mut utf16 = 0usize;
    for (utf8_idx, ch) in text.char_indices() {
        if utf16 >= target_utf16 {
            return utf8_idx;
        }
        let next = utf16 + ch.len_utf16();
        if next > target_utf16 {
            // Caret landed inside a UTF-16 surrogate pair: clamp cleanly to char start.
            return utf8_idx;
        }
        utf16 = next;
    }
    text.len()
}
