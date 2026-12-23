//! The text of a page or feed, in entries that can be compared. Not a browser: it takes tags out and keeps words.

/// Most entries of one page.
const MAX_ENTRIES: usize = 1_000;
const MAX_ENTRY_CHARS: usize = 400;

/// A line of a page, or an entry of a feed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Entry {
    /// What makes it the same entry the next time.
    pub key: String,
    /// All its text, for the words of a rule.
    pub text: String,
    /// What the person sees.
    pub shown: String,
}

/// The start of the next `<name` tag in `lower`, from `from`.
fn open_tag(lower: &str, name: &str, from: usize) -> Option<usize> {
    let needle = format!("<{name}");
    let mut at = from;
    while let Some(found) = lower[at..].find(&needle) {
        let start = at + found;
        let after = lower[start + needle.len()..].chars().next();
        if after.is_none_or(|c| c == '>' || c == '/' || c.is_whitespace()) {
            return Some(start);
        }
        at = start + needle.len();
    }
    None
}

/// Whether `rest` starts with the tag `<name`.
fn starts_tag(rest: &str, name: &str) -> bool {
    let after = rest.strip_prefix('<').and_then(|r| r.strip_prefix(name));
    after.is_some_and(|r| r.is_empty() || r.starts_with(['>', '/', ' ', '\t', '\n', '\r']))
}

/// The inner parts of every `<name>` element. `lower` is `text` in ASCII lower case, so offsets agree.
fn elements<'a>(text: &'a str, lower: &str, name: &str, most: usize) -> Vec<&'a str> {
    let close = format!("</{name}");
    let mut found = Vec::new();
    let mut at = 0;
    while found.len() < most {
        let Some(start) = open_tag(lower, name, at) else {
            break;
        };
        let Some(inner) = lower[start..].find('>').map(|i| start + i + 1) else {
            break;
        };
        if lower[..inner].ends_with("/>") {
            at = inner;
            continue;
        }
        let Some(end) = lower[inner..].find(&close).map(|i| inner + i) else {
            break;
        };
        found.push(&text[inner..end]);
        at = end + close.len();
    }
    found
}

fn unescape(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let end = rest.bytes().take(12).position(|b| b == b';');
        let known = end.and_then(|end| {
            let name = &rest[1..end];
            let c = match name {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                "nbsp" => ' ',
                _ => {
                    let number = name.strip_prefix('#')?;
                    let code = match number.strip_prefix(['x', 'X']) {
                        Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                        None => number.parse().ok()?,
                    };
                    char::from_u32(code).filter(|c| !c.is_control())?
                }
            };
            Some((c, end + 1))
        });
        let (c, used) = known.unwrap_or(('&', 1));
        out.push(c);
        rest = &rest[used..];
    }
    out.push_str(rest);
    out
}

fn is_block(tag: &str) -> bool {
    let name = tag.trim_start_matches('/');
    let name = name
        .split([' ', '\t', '\n', '\r', '/'])
        .next()
        .unwrap_or_default();
    matches!(
        name,
        "address"
            | "article"
            | "aside"
            | "blockquote"
            | "br"
            | "dd"
            | "div"
            | "dl"
            | "dt"
            | "figure"
            | "footer"
            | "form"
            | "h1"
            | "h2"
            | "h3"
            | "h4"
            | "h5"
            | "h6"
            | "header"
            | "hr"
            | "li"
            | "main"
            | "nav"
            | "ol"
            | "option"
            | "p"
            | "pre"
            | "section"
            | "table"
            | "td"
            | "th"
            | "title"
            | "tr"
            | "ul"
    )
}

/// The text without tags; a block starts a new line. Scripts, styles and comments are left out.
fn plain(html: &str) -> String {
    let lower = html.to_ascii_lowercase();
    let mut out = String::with_capacity(html.len() / 2);
    let mut at = 0;
    while let Some(open) = lower[at..].find('<').map(|i| at + i) {
        out.push_str(&html[at..open]);
        let rest = &lower[open..];
        let hidden = ["script", "style", "noscript", "template", "svg"]
            .into_iter()
            .find(|name| starts_tag(rest, name));
        let end = if rest.starts_with("<!--") {
            rest.find("-->").map(|i| i + 3)
        } else if let Some(name) = hidden {
            rest.find(&format!("</{name}"))
                .and_then(|i| rest[i..].find('>').map(|j| i + j + 1))
        } else {
            rest.find('>').map(|i| i + 1)
        };
        let Some(end) = end else {
            // An open tag at the end hides what follows it.
            return out;
        };
        if hidden.is_none() && is_block(&rest[1..end.saturating_sub(1).max(1)]) {
            out.push('\n');
        } else {
            out.push(' ');
        }
        at = open + end;
    }
    out.push_str(&html[at..]);
    out
}

/// One line of words.
fn flat(text: &str) -> String {
    let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
    goat2_contracts::text::clamp_chars(&words, MAX_ENTRY_CHARS)
}

fn feed_text(raw: &str) -> String {
    let raw = raw.replace("<![CDATA[", "").replace("]]>", "");
    // A feed often holds escaped HTML, so tags come out again after unescaping.
    unescape(&plain(&unescape(&plain(&raw))))
}

fn feed(body: &str, lower: &str) -> Vec<Entry> {
    let name = if open_tag(lower, "item", 0).is_some() {
        "item"
    } else {
        "entry"
    };
    let lowered = |part: &str| part.to_ascii_lowercase();
    elements(body, lower, name, MAX_ENTRIES)
        .into_iter()
        .filter_map(|part| {
            let low = lowered(part);
            let first = |tag: &str| {
                elements(part, &low, tag, 1)
                    .first()
                    .map(|inner| flat(&feed_text(inner)))
            };
            let title = first("title").unwrap_or_default();
            let text = flat_all(&feed_text(part));
            let id = first("guid")
                .or_else(|| first("id"))
                .or_else(|| first("link"));
            let key = id
                .filter(|id| !id.is_empty())
                .unwrap_or_else(|| title.clone());
            let shown = if title.is_empty() { flat(&text) } else { title };
            (!shown.is_empty() && !key.is_empty()).then_some(Entry { key, text, shown })
        })
        .collect()
}

fn flat_all(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// The entries of a feed, or the lines of a page.
pub(super) fn entries(body: &str) -> Vec<Entry> {
    let lower = body.to_ascii_lowercase();
    let head = &lower[..lower.floor_char_boundary(2_048)];
    let is_feed = ["rss", "feed", "rdf:rdf"]
        .iter()
        .any(|tag| open_tag(head, tag, 0).is_some());
    if is_feed {
        return feed(body, &lower);
    }
    let text = if head.trim_start().starts_with(['{', '[']) || !body.contains('<') {
        body.to_owned()
    } else {
        unescape(&plain(body))
    };
    // Compared and matched whole; only what is shown is cut.
    text.lines()
        .map(flat_all)
        .filter(|line| line.chars().filter(|c| c.is_alphanumeric()).count() >= 3)
        .take(MAX_ENTRIES)
        .map(|line| Entry {
            key: line.clone(),
            text: line.clone(),
            shown: flat(&line),
        })
        .collect()
}
