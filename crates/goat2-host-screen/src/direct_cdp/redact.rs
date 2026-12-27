//! Redaction for observed page data and screenshot decisions.
use super::dynamic_secrets::DynamicSecretRedactor;
use goat2_host_secrets::redact::{self, FieldAttributes};
use serde_json::{Value, json};

#[path = "redact_observe.rs"]
mod redact_observe;
#[path = "redact_screenshot.rs"]
mod redact_screenshot;

#[cfg(test)]
use redact_observe::clean;
pub(crate) use redact_observe::{
    ObserveLimits, build_read_page_with_options, finalize_observation, lower_limits,
};
#[cfg(test)]
use redact_screenshot::matches_secret;
pub(crate) use redact_screenshot::{
    CollectedField, CollectedFrame, CollectedText, FrameDecision, decide_screenshot_frame,
};
const ROLES: &[&str] = &[
    "alert",
    "alertdialog",
    "application",
    "article",
    "banner",
    "blockquote",
    "button",
    "canvas",
    "caption",
    "cell",
    "checkbox",
    "code",
    "columnheader",
    "combobox",
    "complementary",
    "contentinfo",
    "definition",
    "deletion",
    "dialog",
    "directory",
    "document",
    "emphasis",
    "feed",
    "figure",
    "form",
    "generic",
    "grid",
    "gridcell",
    "group",
    "heading",
    "img",
    "image",
    "insertion",
    "link",
    "list",
    "listbox",
    "listitem",
    "log",
    "main",
    "marquee",
    "math",
    "menu",
    "menubar",
    "menuitem",
    "menuitemcheckbox",
    "menuitemradio",
    "meter",
    "navigation",
    "none",
    "note",
    "option",
    "paragraph",
    "presentation",
    "progressbar",
    "radio",
    "radiogroup",
    "region",
    "row",
    "rowgroup",
    "rowheader",
    "scrollbar",
    "search",
    "searchbox",
    "separator",
    "slider",
    "spinbutton",
    "status",
    "strong",
    "subscript",
    "superscript",
    "switch",
    "tab",
    "table",
    "tablist",
    "tabpanel",
    "term",
    "textbox",
    "time",
    "timer",
    "toolbar",
    "tooltip",
    "tree",
    "treegrid",
    "treeitem",
    "StaticText",
    "LineBreak",
    "text",
    "iframe",
    "Iframe",
    "RootWebArea",
    "WebArea",
    "LabelText",
    "ListMarker",
];

#[derive(Clone, Debug, Default)]
pub(crate) struct FieldDescriptor {
    pub type_: Option<String>,
    pub autocomplete: Option<String>,
    pub name: Option<String>,
    pub id: Option<String>,
    pub aria_label: Option<String>,
    pub placeholder: Option<String>,
    pub title: Option<String>,
    pub label_texts: Vec<String>,
    pub value: Option<String>,
    pub masked_by_css: bool,
}

pub(crate) fn contains_luhn_card_number(s: &str) -> bool {
    (0..s.len()).any(|start| card_number_end(s.as_bytes(), start).is_some())
}
/// The end of the longest run of 13 to 19 digits from start that passes the Luhn check, spaces and dashes
/// inside it aside.
fn card_number_end(bytes: &[u8], start: usize) -> Option<usize> {
    if !bytes[start].is_ascii_digit()
        || (start > 0 && (bytes[start - 1].is_ascii_digit() || bytes[start - 1] == b'-'))
    {
        return None;
    }
    let mut digits = Vec::new();
    let mut end = None;
    for (at, &b) in bytes.iter().enumerate().skip(start) {
        if b == b' ' || b == b'-' {
            continue;
        }
        if !b.is_ascii_digit() || digits.len() == 19 {
            break;
        }
        digits.push(b - b'0');
        if digits.len() < 13 {
            continue;
        }
        let sum: u32 = digits
            .iter()
            .rev()
            .enumerate()
            .map(|(i, d)| {
                let n = u32::from(*d) * if i % 2 == 1 { 2 } else { 1 };
                if n > 9 { n - 9 } else { n }
            })
            .sum();
        if sum.is_multiple_of(10) && matches!(digits[0], 2..=6 | 9) {
            end = Some(at + 1);
        }
    }
    end
}
/// Byte ranges of the payment card numbers in s, in order and without overlaps. Each takes in the ASCII
/// letters and digits glued to it, so neither the last digits of a number nor the rest of a token that holds
/// one stays in view. Every byte is widened over once, however many numbers one token holds.
fn card_number_spans(s: &str) -> Vec<(usize, usize)> {
    let bytes = s.as_bytes();
    let mut spans: Vec<(usize, usize)> = Vec::new();
    for start in 0..bytes.len() {
        let Some(end) = card_number_end(bytes, start) else {
            continue;
        };
        let covered = spans.last().map_or(0, |last| last.1);
        let mut end = end.max(covered);
        while bytes.get(end).is_some_and(glued) {
            end += 1;
        }
        let mut start = start;
        while start > covered && glued(&bytes[start - 1]) {
            start -= 1;
        }
        match spans.last_mut() {
            Some(last) if start <= last.1 => last.1 = end,
            _ => spans.push((start, end)),
        }
    }
    spans
}
/// Replaces every payment card number in s and keeps the text around it.
fn mask_card_numbers(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut from = 0;
    for (start, end) in card_number_spans(s) {
        out.push_str(&s[from..start]);
        out.push_str("[REDACTED]");
        from = end;
    }
    out.push_str(&s[from..]);
    out
}
/// Words that hold a hint of the list below without naming a secret. Only a whole word is set aside, after
/// splitting camelCase: postCardNumber and discardtoken keep their hint.
const PLAIN_WORDS: &[&str] = &[
    "discard",
    "discards",
    "discarded",
    "wildcard",
    "wildcards",
    "cardinal",
    "cardinality",
    "cardboard",
    "cardio",
    "cardiology",
    "scorecard",
    "scorecards",
    "flashcard",
    "flashcards",
    "footprint",
    "footprints",
    "주민센터",
    "주민센터에",
    "주민센터에서",
    "인증샷",
    "인증샷을",
];
/// An instruction not to write a secret into the field. The same patterns as SECRET_ENTRY_WARNING_PATTERN in
/// packages/secret-redaction/src/sensitiveLabels.ts, whose notes say why it is this narrow.
static SECRET_ENTRY_WARNING: std::sync::LazyLock<Option<regex::Regex>> = std::sync::LazyLock::new(
    || {
        regex::Regex::new(concat!(
            r"(?i)(?:비밀\s?번호|비번|인증\s?번호|주민\s?(?:등록\s?)?번호|카드\s?번호|계좌\s?번호|암호|패스워드|패스코드)",
            r"(?:은|는|을|를|이나|나|\s?등은|\s?등을)\s?(?:절대로?\s?)?(?:(?:여기|이곳|이\s?칸|메모|댓글)(?:에는|에)?\s?)?",
            r"(?:적|쓰|남기|넣|입력하|기입하|기재하|작성하)지\s?(?:마세요|마십시오|마시오|말아\s?주세요|말\s?것)",
            r"|\b(?:do not|don['’]t|never) (?:enter|type|write|include|put|leave) (?:(?:your|any|the|a) )?",
            r"(?:(?:door|gate|entry|account|login|card) )?(?:passwords?|passcodes?|pin codes?|verification codes?|card numbers?) ",
            r"(?:here|in this (?:field|box|note)|in (?:the )?(?:notes?|comments?|messages?))\b",
        ))
        .ok()
    },
);
/// A hint in lower case, without the words that only look like a secret's name.
fn hint_words(hint: &str) -> String {
    let mut words = vec![String::new()];
    let mut before = ' ';
    for c in hint.chars() {
        if !c.is_alphanumeric() || (before.is_lowercase() && c.is_uppercase()) {
            words.push(String::new());
        }
        if let Some(word) = words.last_mut() {
            word.push(c);
        }
        before = c;
    }
    words
        .iter()
        .filter(|word| {
            let word = word.trim_matches(|c: char| !c.is_alphanumeric());
            !PLAIN_WORDS.contains(&word.to_lowercase().as_str())
        })
        .map(String::as_str)
        .collect::<String>()
        .to_lowercase()
}
pub(crate) fn is_sensitive_field(d: &FieldDescriptor) -> bool {
    let t = d.type_.as_deref().unwrap_or("").to_ascii_lowercase();
    if [
        "checkbox", "radio", "button", "submit", "reset", "image", "range", "color", "file",
    ]
    .contains(&t.as_str())
    {
        return false;
    }
    let shared = FieldAttributes {
        r#type: d.type_.clone(),
        autocomplete: d.autocomplete.clone(),
        name: d.name.clone(),
        id: d.id.clone(),
    };
    if d.masked_by_css || redact::is_sensitive_field(&shared) {
        return true;
    }
    // What a person reads may tell them not to write a secret here. A filled field may hold one all the same.
    let readable = |s: &String| match SECRET_ENTRY_WARNING.as_ref() {
        Some(warning) if d.value.as_deref() == Some("") => warning.replace_all(s, " ").into_owned(),
        _ => s.clone(),
    };
    let named = [&d.autocomplete, &d.name, &d.id];
    let read = [&d.aria_label, &d.placeholder, &d.title];
    let hints = named.into_iter().flatten().cloned().chain(
        read.into_iter()
            .flatten()
            .chain(d.label_texts.iter())
            .map(readable),
    );
    hints.into_iter().any(|s| {
        let s = hint_words(&s);
        redact::is_secret_name(&s)
            || [
                "one-time-code",
                "cc-number",
                "cc-csc",
                "cc-exp",
                "cc-name",
                "verification",
                "security code",
                "card",
                "cvv",
                "cvc",
                "passcode",
                "패스코드",
                "패스워드",
                "계좌",
                "주민",
                "인증",
                "비밀",
                "암호",
                "카드",
                "생년",
            ]
            .iter()
            .any(|h| s.contains(h))
    }) || d.value.as_deref().is_some_and(contains_luhn_card_number)
}
pub(crate) fn redact_url(raw: &str) -> String {
    rewrite_url(raw, None)
}
/// A query value without the known values it holds as written, decoded; None when it holds none, or when a
/// static rule hides more of it. Writing the query anew spells a raw value in a way no searched form covers.
fn hide_known(written: &str, redactor: Option<&DynamicSecretRedactor>) -> Option<String> {
    let cut = redactor?.redact_forms(written);
    if cut == written || redact::redact_text(written) != written {
        return None;
    }
    let pair = format!("v={cut}");
    url::form_urlencoded::parse(pair.as_bytes())
        .next()
        .map(|(_, value)| value.into_owned())
}
/// [redact_url], where redactor's values are matched in the query values as the page wrote them. Which
/// parameters are secret is decided from their own names first.
fn rewrite_url(raw: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    if raw.to_ascii_lowercase().starts_with("data:") {
        return "data:,…".into();
    }
    let Ok(mut u) = url::Url::parse(raw) else {
        return if raw.contains("://") {
            "[REDACTED]".into()
        } else {
            redact::redact_text(raw)
        };
    };
    let _ = u.set_username("");
    let _ = u.set_password(None);
    let written: Vec<&str> = raw
        .split('#')
        .next()
        .and_then(|address| address.split_once('?'))
        .map(|(_, query)| query.split('&').filter(|pair| !pair.is_empty()).collect())
        .unwrap_or_default();
    let written = |at: usize| written.get(at).and_then(|pair| pair.split_once('='));
    let pairs: Vec<(String, String)> = u
        .query_pairs()
        .enumerate()
        .map(|(at, (k, v))| {
            let key = k.to_lowercase();
            let secret = redact::is_secret_name(&key)
                || [
                    "token",
                    "key",
                    "code",
                    "auth",
                    "sig",
                    "signature",
                    "session",
                    "jwt",
                    "credential",
                    "x-amz-credential",
                ]
                .contains(&key.as_str());
            (
                k.into_owned(),
                if secret {
                    "[REDACTED]".into()
                } else {
                    written(at)
                        .and_then(|(_, value)| hide_known(value, redactor))
                        .unwrap_or_else(|| v.into_owned())
                },
            )
        })
        .collect();
    if u.query().is_some() {
        u.set_query(None);
        u.query_pairs_mut().extend_pairs(pairs);
    }
    if u.fragment().is_some_and(redact::is_secret_name) {
        u.set_fragment(None);
    }
    redact::redact_text(u.as_str())
}
/// First host labels of sign-in, identity, payment and credential pages: the one list for omitted
/// subframes and for origins whose closed shadow roots and file choosers stay out of reach.
const SENSITIVE_HOST_LABELS: &[&str] = &[
    "account", "accounts", "auth", "billing", "card", "cert", "checkout", "id", "identity", "idp",
    "login", "oauth", "passkey", "pay", "payment", "payments", "pg", "signin", "sso", "vault",
];
/// Whether the first label of host names a sign-in, payment or credential page.
pub(crate) fn has_sensitive_host_label(host: &str) -> bool {
    host.split('.').next().is_some_and(|first| {
        SENSITIVE_HOST_LABELS
            .iter()
            .any(|label| first.eq_ignore_ascii_case(label))
    })
}
pub(crate) fn is_sensitive_subframe_url(raw: &str) -> bool {
    let Ok(url) = url::Url::parse(raw) else {
        return false;
    };
    if !matches!(url.scheme(), "http" | "https") {
        return false;
    }
    let Some(host) = url.host_str() else {
        return false;
    };
    has_sensitive_host_label(host)
        || goat2_host_secrets::blocked_hosts::is_blocked_host(host).is_some()
}
/// Fixed 8-bullet mask replacing password bullet runs in AX trees and observed text so password
/// length never leaks through observations (PRD Part 6 §7.2).
pub const FIXED_PASSWORD_MASK: &str =
    "\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}\u{2022}";

/// Chromium masks a hidden password with one glyph per character: U+2022 on macOS and Linux,
/// U+25CF on Windows and the `-webkit-text-security` shapes (U+25E6, U+25A0); U+2219 as the desktop
/// observation's mask glyphs (browser-core `maskPasswordBullets`, used by ObservationDraftBuilder.ts).
fn is_password_bullet(ch: char) -> bool {
    matches!(
        ch,
        '\u{2022}' | '\u{2219}' | '\u{25A0}' | '\u{25CF}' | '\u{25E6}'
    )
}

/// Replaces any contiguous run of 2 or more password mask bullets (`•`, `●`, `◦`, `■`) with the
/// fixed 8-character [`FIXED_PASSWORD_MASK`]. Single bullets (e.g. `"Home • Docs"`, `"● Live"`)
/// are left intact so ordinary webpage separators are never corrupted; 1-char protected AX password
/// fields are masked separately by the `is_protected && !text.is_empty()` branch.
pub(crate) fn mask_password_bullets(raw: &str) -> String {
    mask_bullet_runs(raw, 2)
}

/// [mask_password_bullets] with the shortest run that is masked: 2 in page text, 1 on a protected
/// (password) node, where a single glyph is a one-character password.
fn mask_bullet_runs(raw: &str, min_run: usize) -> String {
    if !raw.chars().any(is_password_bullet) {
        return raw.to_owned();
    }
    let mut out = String::with_capacity(raw.len());
    let mut chars = raw.chars().peekable();
    while let Some(ch) = chars.next() {
        if is_password_bullet(ch) {
            let mut run_len = 1usize;
            while chars.peek().copied().is_some_and(is_password_bullet) {
                let _ = chars.next();
                run_len += 1;
            }
            if run_len >= min_run {
                out.push_str(FIXED_PASSWORD_MASK);
            } else {
                out.push(ch);
            }
        } else {
            out.push(ch);
        }
    }
    out
}

/// Masks password bullet runs and protected/password node values across `Accessibility.*` CDP
/// payloads using fixed 8-character masking: `{ "nodes": [...] }` (getFullAXTree, getPartialAXTree,
/// queryAXTree, getChildAXNodes, getAXNodeAndAncestors) and `{ "node" }` (getRootAXNode).
pub(crate) fn redact_ax_tree_passwords(ax_tree: &mut Value) {
    let Some(holder) = ax_tree.as_object_mut() else {
        return;
    };
    let mut all: Vec<&mut Value> = Vec::new();
    for (key, value) in holder.iter_mut() {
        match (key.as_str(), value) {
            ("nodes", Value::Array(nodes)) => all.extend(nodes.iter_mut()),
            ("node", node @ Value::Object(_)) => all.push(node),
            _ => {}
        }
    }
    for node in all {
        let is_protected = node
            .get("properties")
            .and_then(Value::as_array)
            .is_some_and(|props| {
                props.iter().any(|prop| {
                    let name = prop.get("name").and_then(Value::as_str).unwrap_or("");
                    let val_bool = prop
                        .pointer("/value/value")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                    let val_str = prop
                        .pointer("/value/value")
                        .and_then(Value::as_str)
                        .unwrap_or("");
                    (name == "protected" && val_bool)
                        || (name == "roleDescription"
                            && val_str.to_ascii_lowercase().contains("password"))
                })
            });

        let min_run = if is_protected { 1 } else { 2 };
        for field in ["value", "name", "description"] {
            if let Some(s) = node.pointer_mut(&format!("/{field}/value"))
                && let Some(text) = s.as_str()
            {
                if is_protected && !text.is_empty() && field == "value" {
                    *s = Value::String(FIXED_PASSWORD_MASK.to_owned());
                } else if text.chars().any(is_password_bullet) {
                    *s = Value::String(mask_bullet_runs(text, min_run));
                }
            }
        }
        if let Some(props) = node.get_mut("properties").and_then(Value::as_array_mut) {
            for prop in props {
                if let Some(s) = prop.pointer_mut("/value/value")
                    && let Some(text) = s.as_str()
                    && text.chars().any(is_password_bullet)
                {
                    *s = Value::String(mask_bullet_runs(text, min_run));
                }
            }
        }
    }
}

pub(crate) fn redact_observed_text(raw: &str) -> String {
    redact_observed_with(raw, None)
}
/// [redact_observed_text] with the tab's known values.
pub(crate) fn redact_observed_with(raw: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    redact_layers(raw, redactor, &|s| redact_static_text(s, redactor))
}
/// A page's URL as it may leave the host, with the tab's known values.
pub(crate) fn redact_url_with(raw: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    redact_layers(raw, redactor, &|s| rewrite_url(s, redactor))
}
/// The static rules, then the known values, then card numbers. The static rules cut card-like digits out of a
/// token too, which would keep the rest of it from matching: known values with that many digits go first, and
/// any other token such digits were cut from goes whole. Nothing else goes before the static rules, which read
/// parameter names and token prefixes that a short known value may be part of.
pub(crate) fn redact_layers(
    raw: &str,
    redactor: Option<&DynamicSecretRedactor>,
    rules: &dyn Fn(&str) -> String,
) -> String {
    let raw = redactor.map_or_else(|| raw.to_owned(), |r| r.redact_long_digits(raw));
    let mut text = rules(&raw);
    if holds_card_digits(&raw) {
        text = absorb_glued(&text);
    }
    if let Some(redactor) = redactor {
        text = redactor.redact_text(&text);
    }
    mask_card_numbers(&text)
}
/// Whether a card rule, here or in the static rules, would cut digits out of raw.
fn holds_card_digits(raw: &str) -> bool {
    raw.split(|c: char| !(c.is_ascii_digit() || c == ' ' || c == '-'))
        .filter(|run| run.bytes().filter(u8::is_ascii_digit).count() >= 13)
        .any(|run| contains_luhn_card_number(run) || redact::redact_text(run) != run)
}
fn glued(b: &u8) -> bool {
    b.is_ascii_alphanumeric() || *b == b'_'
}
/// Widens every redaction mark in text over the ASCII letters and digits glued to it.
fn absorb_glued(text: &str) -> String {
    const MARK: &str = "[REDACTED]";
    let glued = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let mut parts = text.split(MARK);
    let mut out = parts.next().unwrap_or_default().to_owned();
    for part in parts {
        out.truncate(out.trim_end_matches(glued).len());
        out.push_str(MARK);
        out.push_str(part.trim_start_matches(glued));
    }
    out
}
/// The static rules without card numbers: password bullets, URLs and known secret formats.
///
/// Known values in a URL's query are matched as written ([rewrite_url]).
fn redact_static_text(raw: &str, redactor: Option<&DynamicSecretRedactor>) -> String {
    let bullet_masked = mask_password_bullets(raw);
    let raw = bullet_masked.as_str();
    let mut out = String::new();
    for part in raw.split_inclusive(char::is_whitespace) {
        if let Some(sep) = part.find("://") {
            let start = part[..sep]
                .char_indices()
                .rev()
                .find(|(_, c)| !c.is_ascii_alphanumeric() && !matches!(c, '+' | '-' | '.'))
                .map_or(0, |(i, c)| i + c.len_utf8());
            let end = part[sep + 3..]
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '(' | ')' | '<' | '>' | '"' | '\'' | '`')
                })
                .map_or(part.len(), |i| sep + 3 + i);
            out.push_str(&part[..start]);
            out.push_str(&rewrite_url(&part[start..end], redactor));
            out.push_str(&part[end..]);
        } else if part.to_ascii_lowercase().starts_with("data:") {
            out.push_str(&redact_url(part.trim_end()));
            out.push_str(&part[part.trim_end().len()..]);
        } else {
            out.push_str(part);
        }
    }
    redact::redact_text(&out)
}
/// Redacts every string and key of a page value as [redact_observed_with] does text, and the numbers the
/// redactor knows. Answers how many values past the depth cap were replaced by `"[max-depth]"`.
pub(crate) fn redact_unknown_value(
    value: &mut Value,
    redactor: Option<&DynamicSecretRedactor>,
) -> usize {
    fn walk(v: &mut Value, depth: usize, cut: &mut usize, redact: &dyn Fn(&str) -> String) {
        if depth > 16 {
            *v = json!("[max-depth]");
            *cut += 1;
            return;
        }
        match v {
            Value::String(s) => *s = redact(s),
            Value::Array(a) => {
                for v in a {
                    walk(v, depth + 1, cut, redact);
                }
            }
            Value::Object(m) => {
                let old = std::mem::take(m);
                for (k, mut v) in old {
                    walk(&mut v, depth + 1, cut, redact);
                    let key = redact(&k);
                    let mut target = key.clone();
                    let mut i = 2;
                    while m.contains_key(&target) {
                        target = format!("{key}#{i}");
                        i += 1;
                    }
                    m.insert(target, v);
                }
            }
            _ => {}
        }
    }
    let mut cut = 0;
    walk(value, 0, &mut cut, &|s| redact_observed_with(s, redactor));
    if let Some(redactor) = redactor {
        redactor.redact_value(value);
    }
    cut
}

#[cfg(test)]
#[path = "redact_tests.rs"]
mod tests;
