//! What a phone alert says: the summary of a reply, the exact text of a request, and why a run ended. One result feeds
//! the phone's own socket ([super::phone_alerts]) and the sealed push ([super::send]); the push relay never reads it.
//!
//! A summary may drop and shorten. A request may not: it is shown as it is, or [AlertContent::body_cut] says that it is
//! not the whole request, and then nothing on the phone may approve it.
//! The cases every surface agrees on are in goat2-contracts/tests/fixtures/phone_alert_content_v1.json.

use goat2_contracts::inline_marks::{strip_inline_marks, strip_inline_marks_streaming};
use goat2_contracts::{
    ApprovalDecision, LogEvent, LogLine, PhoneAlertDetail, RequestKind, RequestOpened,
    RequestOrigin, ThreadCard, ThreadId, TurnItemBody,
    limits::NEEDS_YOU_SUMMARY_MAX_CHARS,
    sealed_push::{MAX_SEALED_PUSH_BODY_BYTES, MAX_SEALED_PUSH_TITLE_BYTES},
};
use goat2_engine_api::{AccountErrorCode, AccountSignal};
use goat2_host_kit::genui_sanitize::BLOCKED_GENUI_NOTICE_PREFIX;
use std::borrow::Cow;
use unicode_segmentation::UnicodeSegmentation;

/// Bytes read and freed of secrets before anything is cut.
const READ_BYTES: usize = 8192;
/// Bytes of the redacted text that are used. A key that crosses this cut was already replaced as a whole.
const SCAN_BYTES: usize = 4096;
/// Widths in columns: a Hangul, Kana, Han or emoji character is 2, a Latin letter 1.
const NAME_COLUMNS: usize = 40;
const BODY_COLUMNS: usize = 140;
/// More lines than this do not fit an expanded alert.
const REQUEST_LINES: usize = 6;
/// What a redacted secret or a refused card leaves in a text.
const REDACTION_MARKS: [&str; 3] = ["[REDACTED]", "[hidden]", BLOCKED_GENUI_NOTICE_PREFIX];

/// The text of an alert, before the thread's or bot's name is known.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlertContent {
    /// A routine's name; a side chat's title is added when the alert goes out.
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub detail: Option<PhoneAlertDetail>,
    pub body_cut: bool,
}

impl AlertContent {
    pub fn summary(text: &str) -> Self {
        Self {
            body: summary(text),
            ..Self::default()
        }
    }

    /// Why a run failed: a cause the phone words itself, and the reason's first readable sentence.
    pub fn failure(reason: Option<&str>) -> Self {
        let Some(reason) = reason else {
            return Self::default();
        };
        Self {
            body: first_readable_sentence(reason),
            detail: cause(reason),
            ..Self::default()
        }
    }

    /// A request, with the log lines it was written with (they hold its item).
    pub fn request(opened: &RequestOpened, lines: &[LogLine]) -> Self {
        let item = opened.item.as_deref().map(|item| &item.body).or_else(|| {
            let id = opened.item_id.as_ref()?;
            lines.iter().find_map(|line| match &line.event {
                LogEvent::ItemCompleted(done) if &done.item.id == id => Some(&done.item.body),
                _ => None,
            })
        });
        let (asked, whole) = match opened.kind {
            RequestKind::Approval => approval_text(opened, item),
            RequestKind::Question => (
                Cow::Borrowed(opened.summary.as_str()),
                takes_typed_answer(opened, item),
            ),
            _ => (Cow::Borrowed(opened.summary.as_str()), true),
        };
        // An engine cuts a summary at this length without a mark.
        let cut_before = matches!(asked, Cow::Borrowed(_))
            && opened.summary.chars().count() >= NEEDS_YOU_SUMMARY_MAX_CHARS;
        let (body, cut) = exact_text(&asked);
        Self {
            subtitle: None,
            body,
            detail: detail_of(&opened.kind),
            body_cut: cut || cut_before || !whole,
        }
    }
}

/// An alert as a phone gets it, on its socket and sealed.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ShownAlert {
    pub title: Option<String>,
    pub subtitle: Option<String>,
    pub body: Option<String>,
    pub detail: Option<PhoneAlertDetail>,
    pub body_cut: bool,
}

/// The names an alert carries: what the person calls the conversation, and the side chat it is in.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AlertNames {
    pub title: Option<String>,
    pub subtitle: Option<String>,
}

/// The names for a thread's card: a side chat goes under its main chat's name.
pub fn alert_names(
    card: Option<ThreadCard>,
    other: impl Fn(&ThreadId) -> Option<ThreadCard>,
) -> AlertNames {
    let Some(card) = card else {
        return AlertNames::default();
    };
    match card.side_chat_of.as_ref().and_then(other) {
        Some(main) => AlertNames {
            title: Some(main.title),
            subtitle: Some(card.title),
        },
        None => AlertNames {
            title: Some(card.title),
            subtitle: None,
        },
    }
}

impl AlertContent {
    /// What the phone gets. With previews hidden on the host it gets no words at all, only what kind of thing happened.
    pub fn shown(&self, names: AlertNames, hide_previews: bool) -> ShownAlert {
        if hide_previews {
            return ShownAlert {
                detail: self.detail.clone(),
                body_cut: self.body_cut || self.detail == Some(PhoneAlertDetail::Approval),
                ..ShownAlert::default()
            };
        }
        ShownAlert {
            title: names.title.as_deref().and_then(name),
            subtitle: self
                .subtitle
                .as_deref()
                .or(names.subtitle.as_deref())
                .and_then(name),
            body: self.body.clone(),
            detail: self.detail.clone(),
            body_cut: self.body_cut,
        }
    }
}

fn detail_of(kind: &RequestKind) -> Option<PhoneAlertDetail> {
    Some(match kind {
        RequestKind::Approval => PhoneAlertDetail::Approval,
        RequestKind::Question => PhoneAlertDetail::Question,
        RequestKind::Decision => PhoneAlertDetail::Decision,
        RequestKind::Signin => PhoneAlertDetail::Signin,
        RequestKind::Secret => PhoneAlertDetail::Secret,
        RequestKind::Handoff => PhoneAlertDetail::Handoff,
        RequestKind::Resend => PhoneAlertDetail::Resend,
        RequestKind::UsageLimit | RequestKind::Unknown(_) => return None,
    })
}

/// Whether words typed into the alert reach whoever asked. An agent's own ask takes them as they are. An engine looks its
/// answer up by the id of the question, which an alert does not carry: it would go on without one, and may want one of
/// its choices or a secret. An ask with more to read or to choose from than its summary is answered in the app too.
fn takes_typed_answer(opened: &RequestOpened, item: Option<&TurnItemBody>) -> bool {
    opened.origin == Some(RequestOrigin::Agent)
        && opened
            .context
            .as_deref()
            .is_none_or(|c| c.trim().is_empty())
        && opened.options.is_none()
        && match item {
            Some(TurnItemBody::UserInputRequest { questions, .. }) => {
                matches!(questions.as_slice(), [q] if q.options.is_empty() && q.question.trim() == opened.summary.trim())
            }
            Some(_) => false,
            None => opened.item_id.is_none(),
        }
}

/// The text of an approval, and whether it is all there is to approve. Only the source of a request can say so
/// ([TurnItemBody::ApprovalRequest]'s exact, or an agent's own ask in its own words): several engines send a fixed
/// label as the prompt.
fn approval_text<'a>(
    opened: &'a RequestOpened,
    item: Option<&TurnItemBody>,
) -> (Cow<'a, str>, bool) {
    let nothing_more = opened
        .context
        .as_deref()
        .is_none_or(|c| c.trim().is_empty())
        && opened.options.is_none()
        && opened.computer_use_app.is_none()
        && opened.code_cell_approval.is_none();
    let Some(TurnItemBody::ApprovalRequest {
        prompt,
        reason,
        options,
        exact,
        ..
    }) = item
    else {
        let agents_own = opened.origin == Some(RequestOrigin::Agent)
            && opened.item.is_none()
            && opened.item_id.is_none()
            // A fenced block is something the app draws, or refuses to.
            && !opened.summary.contains("```");
        return (Cow::Borrowed(&opened.summary), agents_own && nothing_more);
    };
    let Some(prompt) = prompt.as_deref().filter(|p| !p.trim().is_empty()) else {
        return (Cow::Borrowed(&opened.summary), false);
    };
    let acceptable = options.as_ref().is_none_or(|options| {
        options.iter().all(|o| o.warning.is_none())
            && options
                .iter()
                .any(|o| o.decision == ApprovalDecision::Accept)
            && options
                .iter()
                .any(|o| o.decision == ApprovalDecision::Decline)
    });
    let text = match reason.as_deref().map(str::trim) {
        Some(reason) if !reason.is_empty() && reason != prompt => format!("{prompt}\n{reason}"),
        _ => prompt.to_owned(),
    };
    (Cow::Owned(text), *exact && acceptable && nothing_more)
}

/// A request's text as it is, and whether anything but white space at its ends is missing or changed.
fn exact_text(text: &str) -> (Option<String>, bool) {
    let asked = text.trim();
    let (head, more) = head(asked, READ_BYTES);
    let clean = goat2_secret_redaction::redact_text(head);
    let mut cut = more || clean != head || REDACTION_MARKS.iter().any(|mark| clean.contains(mark));
    // A shell reads the carriage return the phone cannot show.
    cut |= clean.contains('\r');
    let mut out = String::with_capacity(clean.len().min(MAX_SEALED_PUSH_BODY_BYTES * 2));
    let mut before = None;
    let mut styled = false;
    for c in clean.replace("\r\n", "\n").chars() {
        // One joiner holds an emoji together; a second one, or one anywhere else, is invisible.
        let joins_emoji =
            (c == '\u{200D}' || (c == '\u{FE0F}' && !styled)) && before.is_some_and(is_pictograph);
        if c == '\n'
            || !(is_invisible(c) || c.is_control() || (c.is_whitespace() && c != ' '))
            || joins_emoji
        {
            out.push(c);
        } else {
            cut = true;
            if c.is_whitespace() {
                out.push(' ');
            }
        }
        styled = joins_emoji && c == '\u{FE0F}';
        if !styled {
            before = Some(c);
        }
    }
    if let Some((end, _)) = out.match_indices('\n').nth(REQUEST_LINES - 1) {
        out.truncate(end);
        cut = true;
    }
    // A character taken out may have hidden a secret from the first pass.
    let safe = goat2_secret_redaction::redact_text(&out);
    cut |= safe != out;
    let (shown, shortened) = fit(safe.trim(), BODY_COLUMNS, MAX_SEALED_PUSH_BODY_BYTES);
    ((!shown.is_empty()).then_some(shown), cut || shortened)
}

/// The first whole sentences of a reply that say something, as plain text. None when only code, tables, fixed
/// phrases ("Done.") or nothing is left.
pub fn summary(text: &str) -> Option<String> {
    let text = readable(text);
    let mut sentences: Vec<(String, bool)> = Vec::new();
    let mut headings: Vec<(String, bool)> = Vec::new();
    for line in Lines::new(&text) {
        let (rest, mark) = strip_markers(line);
        let plain = plain_line(rest);
        let target = if mark == Mark::Heading {
            &mut headings
        } else {
            &mut sentences
        };
        // Marks taken out may have hidden a secret from the first pass.
        let plain = goat2_secret_redaction::redact_text(&plain);
        for sentence in split_sentences(&plain) {
            if !says_nothing(sentence) {
                target.push((sentence.to_owned(), mark == Mark::Item));
            }
        }
    }
    let said = if sentences.is_empty() {
        headings
    } else {
        sentences
    };
    let mut out = String::new();
    let mut after_item = false;
    for (sentence, item) in said {
        if out.is_empty() {
            let (first, shortened) = fit(&sentence, BODY_COLUMNS, MAX_SEALED_PUSH_BODY_BYTES);
            out = first;
            if shortened {
                break;
            }
        } else {
            let joined = format!(
                "{out}{}{sentence}",
                if item || after_item { " · " } else { " " }
            );
            if columns(&joined) > BODY_COLUMNS || joined.len() > MAX_SEALED_PUSH_BODY_BYTES {
                break;
            }
            out = joined;
        }
        after_item = item;
    }
    (!out.is_empty()).then_some(out)
}

/// A thread, bot, chat or routine name for a title line.
pub fn name(text: &str) -> Option<String> {
    let line = one_line(&readable(text));
    let (shown, _) = fit(&line, NAME_COLUMNS, MAX_SEALED_PUSH_TITLE_BYTES);
    (!shown.is_empty()).then_some(shown)
}

/// The start of a text without secrets and inline marks.
fn readable(text: &str) -> String {
    let (start, more) = head(text, READ_BYTES);
    let clean = goat2_secret_redaction::redact_text(start);
    let (kept, cut) = head(&clean, SCAN_BYTES);
    if more || cut {
        // The cut may fall inside a mark: what is unfinished there is held back.
        strip_inline_marks_streaming(kept).into_owned()
    } else {
        strip_inline_marks(kept).into_owned()
    }
}

fn head(text: &str, max: usize) -> (&str, bool) {
    if text.len() <= max {
        return (text, false);
    }
    let mut end = max;
    while !text.is_char_boundary(end) {
        end -= 1;
    }
    (&text[..end], true)
}

/// Why a run ended, when the reason names something the phone has words for.
fn cause(reason: &str) -> Option<PhoneAlertDetail> {
    use AccountErrorCode as C;
    let (reason, _) = head(reason, READ_BYTES);
    if let Some(signal) = AccountSignal::from_error_text(None, &[reason], None, 0) {
        return match signal.code {
            Some(
                C::UsageLimit
                | C::RateLimit
                | C::SpendLimit
                | C::CreditsDepleted
                | C::BillingRequired,
            ) => Some(PhoneAlertDetail::UsageLimit),
            Some(C::CredentialsRevoked | C::AccessRefused) => Some(PhoneAlertDetail::Auth),
            None if signal.http_status == Some(401) => Some(PhoneAlertDetail::Auth),
            None if matches!(signal.http_status, Some(402 | 429)) => {
                Some(PhoneAlertDetail::UsageLimit)
            }
            _ => None,
        };
    }
    let lower = reason.to_lowercase();
    let has = |needles: &[&str]| needles.iter().any(|n| lower.contains(n));
    if has(&[
        "connection reset",
        "connection refused",
        "connection closed",
        "connection lost",
        "stream disconnected",
        "stream closed",
        "network error",
        "network is unreachable",
        "dns error",
        "error sending request",
    ]) {
        Some(PhoneAlertDetail::Network)
    } else if has(&[
        "engine exited",
        "exited unexpectedly",
        "process exited",
        "panicked",
        "crashed",
    ]) {
        Some(PhoneAlertDetail::Crashed)
    } else {
        None
    }
}

/// The first sentence of a reason without a stack frame or a file path.
fn first_readable_sentence(reason: &str) -> Option<String> {
    let text = readable(reason);
    let has_path = |s: &str| {
        s.split_whitespace().any(|word| {
            let word = word.trim_start_matches(['(', '"', '\'', '[']);
            word.starts_with('/')
                || word.starts_with("~/")
                || word.contains(":\\")
                || word.contains("::")
        })
    };
    Lines::new(&text)
        .map(one_line)
        .filter(|line| !line.starts_with("at ") && !line.starts_with("File \""))
        .find_map(|line| {
            split_sentences(&line)
                .into_iter()
                .find(|s| !has_path(s) && s.chars().any(char::is_alphabetic))
                .map(|s| fit(s, BODY_COLUMNS, MAX_SEALED_PUSH_BODY_BYTES).0)
        })
}

/// Lines that hold prose: no code blocks, tables, rules, directives, or lines that are only an image or a tag.
struct Lines<'a> {
    rest: std::iter::Peekable<std::str::Lines<'a>>,
    fence: Option<&'static str>,
    in_table: bool,
}

impl<'a> Lines<'a> {
    fn new(text: &'a str) -> Self {
        Self {
            rest: text.lines().peekable(),
            fence: None,
            in_table: false,
        }
    }
}

impl<'a> Iterator for Lines<'a> {
    type Item = &'a str;

    fn next(&mut self) -> Option<&'a str> {
        while let Some(raw) = self.rest.next() {
            let line = raw.trim();
            if let Some(fence) = self.fence {
                if line.starts_with(fence) {
                    self.fence = None;
                }
                continue;
            }
            self.fence = ["```", "~~~"].into_iter().find(|f| line.starts_with(f));
            if self.fence.is_some() {
                continue;
            }
            self.in_table = line.contains('|')
                && (self.in_table
                    || line.starts_with('|')
                    || self
                        .rest
                        .peek()
                        .is_some_and(|next| is_table_rule(next.trim())));
            if self.in_table
                || line.is_empty()
                || is_rule(line)
                || is_directive(line)
                || (line.starts_with('<') && line.ends_with('>') && !line.contains(' '))
                || (line.starts_with("![") && plain_line(line).is_empty())
            {
                continue;
            }
            return Some(line);
        }
        None
    }
}

fn is_table_rule(line: &str) -> bool {
    line.contains("--")
        && line.contains('|')
        && line.chars().all(|c| matches!(c, '|' | '-' | ':' | ' '))
}

fn is_rule(line: &str) -> bool {
    ['-', '*', '_', '=']
        .iter()
        .any(|&mark| line.len() >= 3 && line.chars().all(|c| c == mark || c == ' '))
}

/// A block directive alone on its line, like ::browser-complete{title="..."}: a note between an engine and its own app.
fn is_directive(line: &str) -> bool {
    line.strip_prefix("::").is_some_and(|rest| {
        let rest = rest.trim_start_matches(':');
        let name =
            rest.trim_start_matches(|c: char| c.is_ascii_alphanumeric() || matches!(c, '-' | '_'));
        name.len() < rest.len() && (name.is_empty() || name.starts_with(['{', '[', ' ']))
    })
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Mark {
    None,
    Heading,
    Item,
}

fn strip_markers(mut line: &str) -> (&str, Mark) {
    let mut mark = Mark::None;
    loop {
        line = line.trim_start();
        let hashes = line.bytes().take_while(|b| *b == b'#').count();
        let digits = line.bytes().take_while(u8::is_ascii_digit).count();
        if (1..=6).contains(&hashes) && line[hashes..].starts_with([' ', '\t']) {
            (line, mark) = (&line[hashes..], Mark::Heading);
        } else if let Some(rest) = line.strip_prefix('>') {
            line = rest;
        } else if let Some(rest) = ["- ", "* ", "+ ", "• "]
            .iter()
            .find_map(|b| line.strip_prefix(b))
        {
            (line, mark) = (rest, Mark::Item);
        } else if let Some(rest) = ["[ ] ", "[x] ", "[X] "]
            .iter()
            .find_map(|b| line.strip_prefix(b))
        {
            line = rest;
        } else if let Some(rest) = (1..=3)
            .contains(&digits)
            .then(|| {
                line[digits..]
                    .strip_prefix(". ")
                    .or_else(|| line[digits..].strip_prefix(") "))
            })
            .flatten()
        {
            (line, mark) = (rest, Mark::Item);
        } else {
            return (line, mark);
        }
    }
}

/// One line without Markdown: links keep their label, addresses their host, code its text. Emphasis goes only as a
/// matched pair around a word, so a lone _, ~ or * always stays.
fn plain_line(line: &str) -> String {
    let mut out = String::with_capacity(line.len());
    let mut rest = line;
    while let Some(c) = rest.chars().next() {
        if c == '`' {
            let ticks = rest.bytes().take_while(|b| *b == b'`').count();
            if let Some(end) = rest[ticks..].find(&rest[..ticks]) {
                out.push_str(&rest[ticks..ticks + end]);
                rest = &rest[ticks + end + ticks..];
                continue;
            }
        }
        if let Some((label, after)) = link(rest) {
            if !rest.starts_with('!') {
                out.push_str(&plain_line(label));
            }
            rest = after;
            continue;
        }
        if (out.is_empty() || out.ends_with(|b: char| !b.is_alphanumeric()))
            && let Some((host, after)) = address(rest)
        {
            out.push_str(host);
            rest = after;
            continue;
        }
        if let Some((inner, after)) = emphasis(&out, rest) {
            out.push_str(&plain_line(inner));
            rest = after;
            continue;
        }
        out.push(c);
        rest = &rest[c.len_utf8()..];
    }
    one_line(&out)
}

/// [label](target) or ![alt](target).
fn link(text: &str) -> Option<(&str, &str)> {
    let open = text.strip_prefix('!').unwrap_or(text).strip_prefix('[')?;
    let close = open.find("](")?;
    if open[..close].contains('[') {
        return None;
    }
    let end = open[close..].find(')')?;
    Some((&open[..close], &open[close + end + 1..]))
}

/// A bare address shortened to its host.
fn address(text: &str) -> Option<(&str, &str)> {
    let bracketed = text.starts_with('<');
    let url = text.strip_prefix('<').unwrap_or(text);
    let rest = url
        .strip_prefix("https://")
        .or_else(|| url.strip_prefix("http://"))?;
    let len = rest
        .find(|c: char| c.is_whitespace() || matches!(c, '>' | ')' | '"' | '<') || !c.is_ascii())
        .unwrap_or(rest.len());
    let path = rest[..len].trim_end_matches(['.', ',', ';', ':', '!', '?']);
    let host_len = path.find(['/', '?', '#']).unwrap_or(path.len());
    let host = path[..host_len]
        .rsplit('@')
        .next()
        .filter(|h| !h.is_empty())?;
    let after = &rest[path.len()..];
    Some((
        host,
        if bracketed {
            after.strip_prefix('>').unwrap_or(after)
        } else {
            after
        },
    ))
}

/// An emphasized run at the start of text, whose outer neighbours are not part of a word or a path.
fn emphasis<'a>(before: &str, text: &'a str) -> Option<(&'a str, &'a str)> {
    let mark = ["***", "**", "__", "~~", "*", "_"]
        .into_iter()
        .find(|m| text.starts_with(m))?;
    let outside = |c: Option<char>| {
        c.is_none_or(|c| {
            !(c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '_' | '*' | '~' | '.'))
        })
    };
    if !outside(before.chars().next_back()) {
        return None;
    }
    let inner_and_rest = &text[mark.len()..];
    let end = inner_and_rest.find(mark)?;
    let (inner, after) = (&inner_and_rest[..end], &inner_and_rest[end + mark.len()..]);
    let edge = |c: Option<char>| {
        c.is_some_and(|c| !c.is_whitespace() && !matches!(c, '/' | '*' | '_' | '~' | '.'))
    };
    let after_ok = after
        .chars()
        .next()
        .is_none_or(|c| !(c.is_ascii_alphanumeric() || matches!(c, '/' | '\\' | '_' | '*' | '~')));
    // __init__ is a name, not bold text.
    let is_name = mark.starts_with('_')
        && inner.is_ascii()
        && (mark == "__" || inner.contains('_'))
        && !inner.contains(' ');
    (edge(inner.chars().next())
        && edge(inner.trim_end_matches('.').chars().next_back())
        && after_ok
        && !is_name)
        .then_some((inner, after))
}

/// White space and control characters as single spaces.
fn one_line(text: &str) -> String {
    text.split(|c: char| c.is_whitespace() || c.is_control())
        .filter(|w| !w.is_empty())
        .collect::<Vec<_>>()
        .join(" ")
}

fn split_sentences(line: &str) -> Vec<&str> {
    let mut out = Vec::new();
    let mut start = 0;
    let mut chars = line.char_indices().peekable();
    while let Some((at, c)) = chars.next() {
        let full_width = matches!(c, '。' | '！' | '？');
        let next = chars.peek().map(|(_, n)| *n);
        let ends = full_width
            && next.is_none_or(|n| !matches!(n, '。' | '！' | '？' | '」' | '』' | '）'))
            || matches!(c, '.' | '!' | '?' | '…') && next.is_some_and(char::is_whitespace);
        if ends {
            let end = at + c.len_utf8();
            out.push(line[start..end].trim());
            start = end;
        }
    }
    out.push(line[start..].trim());
    out.retain(|s| !s.is_empty());
    out
}

/// Whether a sentence only says that something is done, or names a section.
fn says_nothing(sentence: &str) -> bool {
    const PHRASES: [&str; 44] = [
        "완료",
        "완료했습니다",
        "완료했어요",
        "완료됐습니다",
        "완료되었습니다",
        "작업을 완료했습니다",
        "작업을 완료했어요",
        "작업이 완료되었습니다",
        "작업을 마쳤습니다",
        "모두 완료했습니다",
        "다 했습니다",
        "다 했어요",
        "끝났습니다",
        "요약",
        "결과",
        "변경 사항",
        "검증",
        "네",
        "done",
        "all done",
        "completed",
        "complete",
        "finished",
        "task completed",
        "task complete",
        "summary",
        "result",
        "results",
        "changes",
        "what changed",
        "verification",
        "ok",
        "sure",
        "完了",
        "完了しました",
        "まとめ",
        "已完成",
        "完成",
        "总结",
        "listo",
        "hecho",
        "terminé",
        "fertig",
        "готово",
    ];
    let bare = sentence
        .trim_matches(|c: char| !c.is_alphanumeric())
        .to_lowercase();
    (bare.is_empty() && !sentence.chars().any(is_pictograph)) || PHRASES.contains(&bare.as_str())
}

/// Text within a width and a byte limit; a longer one is cut at its last space, or between whole characters, and
/// ends with an ellipsis. Returns whether it was cut.
fn fit(text: &str, max_columns: usize, max_bytes: usize) -> (String, bool) {
    if columns(text) <= max_columns && text.len() <= max_bytes {
        return (text.to_owned(), false);
    }
    let (mut used, mut end) = (0, 0);
    for (at, cluster) in text.grapheme_indices(true) {
        used += cluster_columns(cluster);
        let next = at + cluster.len();
        if used > max_columns - 1 || next > max_bytes - '…'.len_utf8() {
            break;
        }
        end = next;
    }
    let kept = &text[..end];
    // A cut inside a word goes back to the space before it, unless the text is one long word.
    let kept = match kept.rfind([' ', '\n']) {
        Some(space) if !text[end..].starts_with([' ', '\n']) && space > 0 => &kept[..space],
        _ => kept,
    };
    (format!("{}…", kept.trim_end()), true)
}

fn columns(text: &str) -> usize {
    text.graphemes(true).map(cluster_columns).sum()
}

/// An emoji sequence is one wide character, whatever it is made of.
fn cluster_columns(cluster: &str) -> usize {
    cluster
        .chars()
        .map(|c| {
            if is_wide(c) {
                2
            } else {
                usize::from(!c.is_control())
            }
        })
        .max()
        .unwrap_or(0)
}

fn is_wide(c: char) -> bool {
    matches!(u32::from(c),
        0x1100..=0x115F | 0x2E80..=0x303E | 0x3041..=0xA4CF | 0xA960..=0xA97F | 0xAC00..=0xD7A3
        | 0xF900..=0xFAFF | 0xFE30..=0xFE6F | 0xFF00..=0xFF60 | 0xFFE0..=0xFFE6 | 0x20000..=0x3FFFD)
        || is_pictograph(c)
}

fn is_pictograph(c: char) -> bool {
    matches!(u32::from(c), 0x231A..=0x231B | 0x23E9..=0x23F3 | 0x2600..=0x27BF | 0x2B50 | 0x2B55 | 0x1F000..=0x1FAFF)
}

/// Characters that show nothing or reorder what is shown: with one inside, the text looks like another.
fn is_invisible(c: char) -> bool {
    matches!(u32::from(c),
        0x00AD | 0x034F | 0x061C | 0x115F..=0x1160 | 0x17B4..=0x17B5 | 0x180B..=0x180F | 0x200B..=0x200F | 0x2028..=0x202E
        | 0x2060..=0x206F | 0x2800 | 0x3164 | 0xFE00..=0xFE0F | 0xFEFF | 0xFFA0 | 0xFFF9..=0xFFFB | 0xE0000..=0xE0FFF)
}

#[cfg(test)]
#[path = "content_tests.rs"]
mod tests;
