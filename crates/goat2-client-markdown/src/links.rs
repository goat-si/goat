//! Link classification: what a link opens, or why it must not open.
//!
//! File links follow `packages/goat2-client/src/shared/markdownLinks.ts` (`parseMarkdownFileLink`) and
//! `fileLinks.ts` (`splitFilePathPosition`, `parseFileUrlHref`). Schemes follow web's react-markdown
//! `defaultUrlTransform` allowlist (http, https, mailto) plus GOAT's thread, app and file links; every other
//! scheme is blocked.
//!
//! The text of a message can come from an agent or another person, so an app link (`goat2://...`) opens only places in the
//! app. Links that pair a machine, approve something or sign in are blocked here, whatever the app does with them.

/// Where a link goes.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum LinkTarget {
    /// `http://` or `https://` (`www.` autolinks get `http://`).
    Web { url: String },
    /// `mailto:`.
    Email { address: String },
    /// `goat-thread://v1/<id>` (or legacy `t3-thread://v1/<id>`), or a sent mention `thread:<id>`. A mention of a thread on
    /// another machine, `thread:<node>:<id>`, reads as `goat2-remote:<node>:<id>`.
    Thread { thread_id: String },
    /// `goat-citation://v1/...` (or `t3-citation`): a source the agent cited.
    Citation { href: String },
    /// `goat-context://v1/<kind>/<id>` (or `t3-context`): a context reference from the composer. Also an app link
    /// (`goat2://threads/<env>/<id>`), for the app's own deep link parser.
    Context { href: String },
    /// A local file: `file://` URL, absolute path or workspace-relative path. `line` / `column` /
    /// `end_line` come from `:42`, `:42:7`, `:42-64`, `#L42`, `#L42C7` or `#L42-L64`. `network`: a UNC
    /// or `file://host/` path; opening one makes Windows sign in to that host.
    File {
        path: String,
        line: Option<u32>,
        column: Option<u32>,
        end_line: Option<u32>,
        network: bool,
    },
    /// `#fragment` inside the same document.
    Anchor { fragment: String },
    /// A relative reference that is not a file path (for example `docs/` without a file name is a file
    /// folder, but `?q=1` is not).
    Relative { href: String },
    /// Must not be opened.
    Blocked { reason: BlockedReason },
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum BlockedReason {
    /// `javascript:`, `vbscript:`, `data:`.
    DangerousScheme,
    /// Any other scheme (web's `defaultUrlTransform` drops them too).
    UnsupportedScheme,
    /// Nothing left after trimming.
    Empty,
}

/// Classifies a decoded link destination.
pub fn classify_link(href: &str) -> LinkTarget {
    // Browsers drop ASCII tab and newline anywhere in a URL and C0 controls / spaces at both ends,
    // so `java\tscript:` and `\u{1}javascript:` must read as `javascript:`.
    let cleaned: String = href
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    if cleaned.is_empty() {
        return LinkTarget::Blocked {
            reason: BlockedReason::Empty,
        };
    }
    if let Some((scheme, rest)) = scheme_of(&cleaned) {
        let lower = scheme.to_ascii_lowercase();
        if matches!(lower.as_str(), "javascript" | "vbscript" | "data") {
            return LinkTarget::Blocked {
                reason: BlockedReason::DangerousScheme,
            };
        }
        if !rest.starts_with("//") && is_position_only(rest) {
            // `main.rs:42` is a file position; `tel:123` is a scheme.
            return parse_file_link(&cleaned).unwrap_or(LinkTarget::Blocked {
                reason: BlockedReason::UnsupportedScheme,
            });
        }
        return match lower.as_str() {
            "http" | "https" => LinkTarget::Web { url: cleaned },
            "mailto" => LinkTarget::Email {
                address: percent_decode(rest.split(['?', '#']).next().unwrap_or_default()),
            },
            "goat-thread" | "t3-thread" => thread_target(rest),
            "thread" => mentioned_thread(rest),
            "goat2" | "goat" if is_place_in_app(rest) => LinkTarget::Context { href: cleaned },
            "goat-citation" | "t3-citation" if rest.starts_with("//v1/") => {
                LinkTarget::Citation { href: cleaned }
            }
            "goat-context" | "t3-context" if rest.starts_with("//v1/") => {
                LinkTarget::Context { href: cleaned }
            }
            "file" => file_url_target(&cleaned).unwrap_or(LinkTarget::Blocked {
                reason: BlockedReason::UnsupportedScheme,
            }),
            _ => LinkTarget::Blocked {
                reason: BlockedReason::UnsupportedScheme,
            },
        };
    }
    if let Some(fragment) = cleaned.strip_prefix('#') {
        return LinkTarget::Anchor {
            fragment: percent_decode(fragment),
        };
    }
    if cleaned.starts_with("//") {
        // Protocol-relative: leaves the document's origin, which a chat message does not have.
        return LinkTarget::Blocked {
            reason: BlockedReason::UnsupportedScheme,
        };
    }
    match parse_file_link(&cleaned) {
        Some(target) => target,
        None => LinkTarget::Relative { href: cleaned },
    }
}

/// `scheme:rest` when `href` starts like a URL scheme (`C:\\x` is a Windows path, not a scheme).
fn scheme_of(href: &str) -> Option<(&str, &str)> {
    let colon = href.find(':')?;
    let scheme = &href[..colon];
    let rest = &href[colon + 1..];
    let mut chars = scheme.chars();
    let first = chars.next()?;
    if !first.is_ascii_alphabetic()
        || !chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
        || is_windows_absolute(href)
        || is_encoded_windows_drive(href)
    {
        return None;
    }
    Some((scheme, rest))
}

/// `scheme:rest` when `href` names a scheme rather than a file position (`main.rs:42`).
fn split_scheme(href: &str) -> Option<(&str, &str)> {
    let (scheme, rest) = scheme_of(href)?;
    if !rest.starts_with("//") && is_position_only(rest) {
        return None;
    }
    Some((scheme, rest))
}

/// `goat-thread://v1/<id>`: the id as written (thread ids may hold percent escapes of their own), one
/// path segment, no query or fragment, never `.` or `..` (also when percent-encoded).
fn thread_target(rest: &str) -> LinkTarget {
    let id = rest.strip_prefix("//v1/").unwrap_or_default();
    let decoded = percent_decode(id);
    let bad = id.is_empty()
        || id.contains(['/', '?', '#', '\\'])
        || id.chars().any(|c| c.is_whitespace() || c.is_control())
        || matches!(decoded.as_str(), "." | "..")
        || decoded.contains(['/', '\\']);
    if bad {
        return LinkTarget::Blocked {
            reason: BlockedReason::UnsupportedScheme,
        };
    }
    LinkTarget::Thread {
        thread_id: id.to_string(),
    }
}

/// `thread:<id>` or `thread:<node>:<id>`, as the composer writes a mention into a sent message
/// (`context_serializer.rs`, goat2-client-core). Both parts are percent-encoded, a `:` inside them too.
fn mentioned_thread(rest: &str) -> LinkTarget {
    let (node, id) = match rest.split_once(':') {
        Some((node, id)) => (Some(node), id),
        None => (None, rest),
    };
    let is_id = |part: &str| !part.contains(['?', '#', ':']) && is_plain_segment(part);
    if !is_id(id) || !node.is_none_or(is_id) {
        return LinkTarget::Blocked {
            reason: BlockedReason::UnsupportedScheme,
        };
    }
    let id = percent_decode(id);
    LinkTarget::Thread {
        thread_id: match node {
            Some(node) => format!("goat2-remote:{node}:{id}"),
            None => id,
        },
    }
}

/// First path parts of the app links both phone apps open (`GoatRouteTable`, `links/routes.rs` in goat2-client-core).
const APP_PLACES: [&str; 20] = [
    "approvals",
    "artifact",
    "artifacts",
    "bot",
    "bots",
    "decisions",
    "handoff",
    "handoffs",
    "inbox",
    "library",
    "media",
    "new",
    "notes",
    "pr",
    "projects",
    "prs",
    "pull-requests",
    "settings",
    "thread",
    "threads",
];

/// Settings pages a message must not lead to: they pair a machine, sign in or delete the account.
const BLOCKED_SETTINGS: [&str; 4] = ["account/delete", "auth", "environment-new", "waitlist"];

/// Whether `//<path>?<query>` of an app link names a place in the app. Unknown paths do not.
fn is_place_in_app(rest: &str) -> bool {
    let Some(rest) = rest.strip_prefix("//") else {
        return false;
    };
    let path = rest.split(['?', '#']).next().unwrap_or_default();
    let segments: Vec<&str> = path.split('/').filter(|part| !part.is_empty()).collect();
    let is_known = |head: &str| APP_PLACES.contains(&head.to_ascii_lowercase().as_str());
    let [head, page @ ..] = segments.as_slice() else {
        return false;
    };
    if path.starts_with('/') || !is_known(head) || !page.iter().all(|part| is_link_segment(part)) {
        return false;
    }
    // The apps decode a path before or after they split it, so an encoded `/` counts as one here.
    let decoded: Vec<String> = page
        .iter()
        .map(|part| percent_decode(&percent_decode(part)).to_ascii_lowercase())
        .collect();
    let steps: Vec<&str> = decoded
        .iter()
        .flat_map(|part| part.split('/'))
        .map(str::trim)
        .filter(|step| !step.is_empty())
        .collect();
    let is_blocked_setting = head.eq_ignore_ascii_case("settings")
        && BLOCKED_SETTINGS.iter().any(|blocked| {
            let blocked: Vec<&str> = blocked.split('/').collect();
            steps.starts_with(&blocked)
        });
    // `git-confirm` brings the action to confirm with it, such as a push.
    let is_prepared_action = steps.contains(&"git-confirm");
    !is_blocked_setting && !is_prepared_action
}

/// A part of a path that stays one part when it is decoded, also twice, and never leads to its parent.
fn is_plain_segment(part: &str) -> bool {
    is_link_segment(part) && !percent_decode(&percent_decode(part)).contains('/')
}

/// Like [is_plain_segment], but an encoded `/` is allowed: a repository or a note path is one part of an app link.
fn is_link_segment(part: &str) -> bool {
    let once = percent_decode(part);
    let twice = percent_decode(&once);
    // An escape that does not decode leaves the text as it was.
    let is_malformed = part.contains('%') && once == part;
    !part.is_empty()
        && !is_malformed
        && !part.contains(char::is_whitespace)
        && [part, &once, &twice].iter().all(|text| {
            !text.contains('\\')
                && !text.contains(char::is_control)
                && !text.split('/').any(|step| matches!(step, "." | ".."))
        })
}

/// `file:///Users/a/b.rs#L3`, `file://localhost/x`, `file://server/share/x` (UNC), `file:/x`.
fn file_url_target(href: &str) -> Option<LinkTarget> {
    let rest = &href["file:".len()..];
    let (body, hash) = match rest.find('#') {
        Some(at) => (&rest[..at], &rest[at..]),
        None => (rest, ""),
    };
    let body = body.split('?').next().unwrap_or_default();
    let path = if let Some(after) = body.strip_prefix("//") {
        let slash = after.find('/').unwrap_or(after.len());
        let host = &after[..slash];
        let path = &after[slash..];
        if host.is_empty() || host.eq_ignore_ascii_case("localhost") {
            path.to_string()
        } else {
            format!("\\\\{}{}", host, path.replace('/', "\\"))
        }
    } else {
        body.to_string()
    };
    if path.is_empty() {
        return None;
    }
    let path = strip_slash_prefixed_windows_drive(&percent_decode(&path)).to_string();
    let hash = percent_decode(hash);
    let position = split_file_path_position(&path, &hash);
    Some(position.into_target())
}

struct FilePosition {
    path: String,
    line: Option<u32>,
    column: Option<u32>,
    end_line: Option<u32>,
}

impl FilePosition {
    fn into_target(self) -> LinkTarget {
        // Windows reads any two leading separators (`\\`, `//`, `/\`, `\/`) as a UNC host.
        let network = self.path.len() >= 2
            && self.path.as_bytes()[..2]
                .iter()
                .all(|&b| b == b'/' || b == b'\\');
        LinkTarget::File {
            path: self.path,
            line: self.line,
            column: self.column,
            end_line: self.end_line,
            network,
        }
    }
}

/// `path:12`, `path:12:3`, `path:12-20`, else a `#L12` / `#L12C3` / `#L12-L20` hash.
fn split_file_path_position(path: &str, hash: &str) -> FilePosition {
    let (stem, numbers) = match position_suffix(path) {
        Some((stem, numbers)) => (stem, Some(numbers)),
        None => (path, position_hash(hash)),
    };
    let Some((line, column, end_line)) = numbers else {
        return FilePosition {
            path: path.to_string(),
            line: None,
            column: None,
            end_line: None,
        };
    };
    let line = line.filter(|n| *n > 0);
    FilePosition {
        path: stem.to_string(),
        line,
        column: column.filter(|n| *n > 0),
        end_line: match (line, end_line) {
            (Some(l), Some(e)) if e > l => Some(e),
            _ => None,
        },
    }
}

type Position = (Option<u32>, Option<u32>, Option<u32>);

fn digits(s: &str) -> Option<u32> {
    if s.is_empty() || s.len() > 9 || !s.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    s.parse().ok()
}

/// `:(\d+)(?::(\d+)|-(\d+))?$` at the end of `path`.
fn position_suffix(path: &str) -> Option<(&str, Position)> {
    // The last `:` followed by digits, optionally preceded by `:<digits>` for `:line:col`.
    let last = path.rfind(':')?;
    let tail = &path[last + 1..];
    if let Some((line, end)) = tail.split_once('-') {
        let (line, end) = (digits(line)?, digits(end)?);
        return Some((&path[..last], (Some(line), None, Some(end))));
    }
    let n = digits(tail)?;
    let before = &path[..last];
    if let Some(prev) = before.rfind(':')
        && let Some(line) = digits(&before[prev + 1..])
    {
        return Some((&path[..prev], (Some(line), Some(n), None)));
    }
    Some((before, (Some(n), None, None)))
}

/// `^#L(\d+)(?:C(\d+)|-L?(\d+))?$`, case-insensitive.
fn position_hash(hash: &str) -> Option<Position> {
    let rest = hash.strip_prefix('#')?;
    let rest = rest.strip_prefix(['L', 'l'])?;
    let end = rest
        .find(|c: char| !c.is_ascii_digit())
        .unwrap_or(rest.len());
    let line = digits(&rest[..end])?;
    let tail = &rest[end..];
    if tail.is_empty() {
        return Some((Some(line), None, None));
    }
    if let Some(col) = tail.strip_prefix(['C', 'c']) {
        return Some((Some(line), Some(digits(col)?), None));
    }
    let range = tail.strip_prefix('-')?;
    let range = range.strip_prefix(['L', 'l']).unwrap_or(range);
    Some((Some(line), None, Some(digits(range)?)))
}

fn is_position_only(s: &str) -> bool {
    if let Some((line, rest)) = s.split_once(':') {
        return digits(line).is_some() && digits(rest).is_some();
    }
    if let Some((line, end)) = s.split_once('-') {
        return digits(line).is_some() && digits(end).is_some();
    }
    digits(s).is_some()
}

pub(crate) fn is_windows_absolute(path: &str) -> bool {
    let b = path.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/'))
        || path.starts_with("\\\\")
}

/// `C:%5Cwork`: a drive path whose first separator is percent-encoded, as Codex file citations write it.
fn is_encoded_windows_drive(href: &str) -> bool {
    let b = href.as_bytes();
    b.len() >= 5
        && b[0].is_ascii_alphabetic()
        && b[1] == b':'
        && b[2] == b'%'
        && (b[3..5].eq_ignore_ascii_case(b"5c") || b[3..5].eq_ignore_ascii_case(b"2f"))
}

fn strip_slash_prefixed_windows_drive(path: &str) -> &str {
    match path.strip_prefix('/') {
        Some(rest) if is_windows_absolute(rest) && !rest.starts_with("\\\\") => rest,
        _ => path,
    }
}

/// `decodeURIComponent`, or the input unchanged when it does not decode to UTF-8.
pub(crate) fn percent_decode(s: &str) -> String {
    if !s.contains('%') {
        return s.to_string();
    }
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = |c: u8| (c as char).to_digit(16);
            match (
                b.get(i + 1).copied().and_then(hex),
                b.get(i + 2).copied().and_then(hex),
            ) {
                (Some(h), Some(l)) => {
                    out.push((h * 16 + l) as u8);
                    i += 3;
                    continue;
                }
                _ => return s.to_string(),
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| s.to_string())
}

const POSIX_FILE_ROOT_PREFIXES: [&str; 24] = [
    "/Users/",
    "/home/",
    "/tmp/",
    "/var/",
    "/etc/",
    "/opt/",
    "/mnt/",
    "/Volumes/",
    "/private/",
    "/root/",
    "/usr/",
    "/bin/",
    "/sbin/",
    "/lib/",
    "/lib64/",
    "/srv/",
    "/dev/",
    "/proc/",
    "/sys/",
    "/run/",
    "/boot/",
    "/media/",
    "/workspace/",
    "/workspaces/",
];

const EXTENSIONLESS_FILE_NAMES: [&str; 27] = [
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

/// `parseMarkdownFileLink` for a destination without a scheme.
fn parse_file_link(href: &str) -> Option<LinkTarget> {
    let (path_part, hash) = match href.find('#') {
        Some(at) => (&href[..at], &href[at..]),
        None => (href, ""),
    };
    let path_part = path_part.split('?').next().unwrap_or_default();
    let decoded = percent_decode(path_part.trim());
    let path = strip_slash_prefixed_windows_drive(&decoded);
    let hash = percent_decode(hash.trim());
    if path.is_empty() || split_scheme(path).is_some() {
        return None;
    }
    let position = split_file_path_position(path, &hash);
    if has_elided_segment(&position.path) || !looks_like_file_path(&position.path, path) {
        return None;
    }
    Some(position.into_target())
}

fn has_elided_segment(path: &str) -> bool {
    path.split(['/', '\\'])
        .any(|segment| segment == "…" || (segment.len() >= 3 && segment.bytes().all(|b| b == b'.')))
}

fn has_relative_prefix(path: &str) -> bool {
    path.starts_with("~/") || path.starts_with("./") || path.starts_with("../")
}

fn has_file_extension(name: &str) -> bool {
    match name.rfind('.') {
        Some(dot) => {
            let ext = &name[dot + 1..];
            !ext.is_empty()
                && ext
                    .bytes()
                    .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
        }
        None => false,
    }
}

fn looks_like_file_path(path: &str, authored: &str) -> bool {
    if is_windows_absolute(path) || has_relative_prefix(path) {
        return true;
    }
    if path.starts_with('/') {
        return looks_like_posix_path(authored);
    }
    if EXTENSIONLESS_FILE_NAMES.contains(&path) {
        return true;
    }
    is_relative_file_path(authored) || is_relative_file_name(path)
}

fn looks_like_posix_path(path: &str) -> bool {
    if POSIX_FILE_ROOT_PREFIXES.iter().any(|p| path.starts_with(p))
        || position_suffix(path).is_some()
    {
        return true;
    }
    let base = &path[path.rfind('/').map_or(0, |i| i + 1)..];
    EXTENSIONLESS_FILE_NAMES.contains(&base) || has_file_extension(base)
}

/// `[\p{L}\p{M}\p{N}._$+@()[\]-]` (`@` only when `at`).
fn is_name_char(c: char, at: bool) -> bool {
    c.is_alphanumeric()
        || matches!(c, '.' | '_' | '$' | '+' | '(' | ')' | '[' | ']' | '-')
        || (at && c == '@')
        || is_combining_mark(c)
}

fn is_combining_mark(c: char) -> bool {
    matches!(c as u32, 0x0300..=0x036F | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// Words of name characters separated by runs of spaces: `NAME(?: +NAME)*`.
fn is_spaced_name(s: &str, at: bool) -> bool {
    !s.is_empty()
        && !s.starts_with(' ')
        && !s.ends_with(' ')
        && s.split(' ')
            .all(|w| w.is_empty() || w.chars().all(|c| is_name_char(c, at)))
}

/// `RELATIVE_FILE_PATH_PATTERN`: one or more `name/` folders, then an optional name with a position.
fn is_relative_file_path(path: &str) -> bool {
    let Some(slash) = path.rfind('/') else {
        return false;
    };
    let (folders, last) = (&path[..slash], &path[slash + 1..]);
    if !folders.split('/').all(|f| is_spaced_name(f, true)) {
        return false;
    }
    if last.is_empty() {
        return true;
    }
    let last = position_suffix(last).map_or(last, |(stem, _)| stem);
    is_spaced_name(last, true)
}

/// `RELATIVE_FILE_NAME_PATTERN`: a single name with an extension (no `@`).
fn is_relative_file_name(path: &str) -> bool {
    let name = position_suffix(path).map_or(path, |(stem, _)| stem);
    let Some(dot) = name.rfind('.') else {
        return false;
    };
    let (stem, ext) = (&name[..dot], &name[dot + 1..]);
    is_spaced_name(stem, false)
        && !ext.is_empty()
        && ext
            .chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '-' || is_combining_mark(c))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn file(
        path: &str,
        line: Option<u32>,
        column: Option<u32>,
        end_line: Option<u32>,
    ) -> LinkTarget {
        LinkTarget::File {
            path: path.to_string(),
            line,
            column,
            end_line,
            network: path.starts_with("\\\\"),
        }
    }

    const DANGEROUS: LinkTarget = LinkTarget::Blocked {
        reason: BlockedReason::DangerousScheme,
    };
    const UNSUPPORTED: LinkTarget = LinkTarget::Blocked {
        reason: BlockedReason::UnsupportedScheme,
    };

    #[test]
    fn blocks_script_and_data_urls_even_obfuscated() {
        for href in [
            "javascript:alert(1)",
            "JaVaScRiPt:alert(1)",
            "java\tscript:alert(1)",
            "java\nscript:alert(1)",
            " \u{1}javascript:alert(1)",
            "vbscript:msgbox",
            "data:text/html,<script>alert(1)</script>",
            "DATA:image/png;base64,AAAA",
        ] {
            assert_eq!(classify_link(href), DANGEROUS, "{href:?}");
        }
        for href in [
            "ftp://x",
            "tel:123",
            "intent://x",
            "//evil.example/x",
            "c:alert",
        ] {
            assert_eq!(classify_link(href), UNSUPPORTED, "{href:?}");
        }
        assert_eq!(
            classify_link("  "),
            LinkTarget::Blocked {
                reason: BlockedReason::Empty
            }
        );
    }

    #[test]
    fn thread_citation_context() {
        assert_eq!(
            classify_link("goat-thread://v1/thr%5Fa"),
            LinkTarget::Thread {
                thread_id: "thr%5Fa".into()
            }
        );
        for bad in [
            "goat-thread://v1/..",
            "goat-thread://v1/%2e%2e",
            "goat-thread://v1/a/b",
            "goat-thread://v1/a?b",
            "goat-thread://v1/a#b",
            "goat-thread://v1/",
        ] {
            assert_eq!(classify_link(bad), UNSUPPORTED, "{bad:?}");
        }
        assert_eq!(
            classify_link("goat-citation://v1/c1"),
            LinkTarget::Citation {
                href: "goat-citation://v1/c1".into()
            }
        );
        assert_eq!(
            classify_link("t3-context://v1/file/x"),
            LinkTarget::Context {
                href: "t3-context://v1/file/x".into()
            }
        );
        assert_eq!(
            classify_link("main.rs:12"),
            file("main.rs", Some(12), None, None)
        );
    }

    #[test]
    fn a_mentioned_thread_opens_that_thread() {
        let thread = |id: &str| LinkTarget::Thread {
            thread_id: id.into(),
        };
        // As composer mentions are sent: the id, and the machine before it when it is another one.
        for (href, id) in [
            ("thread:thr_a", "thr_a"),
            ("THREAD:thr_a", "thr_a"),
            ("thread:thr_%28c%29", "thr_(c)"),
            ("thread:thr%255Fa", "thr%5Fa"),
            ("thread:mac-studio:thr_a", "goat2-remote:mac-studio:thr_a"),
            ("thread:node%3A1:thr_a", "goat2-remote:node%3A1:thr_a"),
        ] {
            assert_eq!(classify_link(href), thread(id), "{href:?}");
        }
        for bad in [
            "thread:",
            "thread::thr_a",
            "thread:node:",
            "thread:a:b:c",
            "thread:..",
            "thread:%2e%2e",
            "thread:node:%2e%2e",
            "thread:a/b",
            "thread:a%2Fb",
            "thread:a%252Fb",
            "thread:a%5Cb",
            "thread:a b",
            "thread:a%0Ab",
            "thread:a?b",
            "thread:a#b",
            "thread://thr_a",
            "thread:goat-thread://v1/thr_a",
            "thread:javascript:alert(1)//",
        ] {
            assert_eq!(classify_link(bad), UNSUPPORTED, "{bad:?}");
        }
    }

    #[test]
    fn app_links_open_places_in_the_app() {
        for path in [
            "threads",
            "threads/env-1/thr-9",
            "threads/env%201/thr-9?message=m1#x",
            "threads/env-1/thr-9/pull-requests",
            "thread/env-1/thr-9",
            "bot",
            "bots/env-1/bot-1",
            "inbox?filter=approvals",
            "library",
            "decisions",
            "decisions/env-1/req-1",
            "approvals",
            "handoff",
            "handoffs/env-1/ho-1?threadId=thr-5",
            "artifact/env-1/a1",
            "artifacts/env-1/a1",
            "notes/env-1/folder%2Fnote.md",
            "media/env-1",
            "projects/env-1/p1/files",
            "pr/env-1/7",
            "prs/env-1/owner/name/7",
            "pull-requests/env-1/p1/owner%2Fname/7",
            "settings",
            "settings/usage?tab=limits",
            "settings/account",
            "new?prompt=hello",
            "new/draft",
        ] {
            for scheme in ["goat2", "goat", "GOAT2"] {
                let href = format!("{scheme}://{path}");
                let expected = LinkTarget::Context { href: href.clone() };
                assert_eq!(classify_link(&href), expected, "{href:?}");
            }
        }
    }

    #[test]
    fn app_links_never_pair_approve_or_sign_in() {
        for path in [
            "",
            "/",
            "pair",
            "pair?pen=abc&relay=wss%3A%2F%2Fevil.example",
            "PAIR?pen=abc",
            "p%61ir?pen=abc",
            "/pair?pen=abc",
            "connect/join?token=t",
            "connect-onboarding",
            "connections",
            "connections/new?pen=abc",
            "settings/environment-new?pen=abc",
            "settings//environment-new",
            "settings/environment%2Dnew",
            "Settings/Environment-New",
            "settings/account/delete",
            // The iOS app decodes a path before it trims the slashes.
            "settings/account/delete%2F",
            "settings/account%2Fdelete",
            "settings/%2Faccount/delete",
            "settings/account/delete%252F",
            "settings/environment-new%2F?pen=abc",
            "settings/environment-new%20?pen=abc",
            "settings/environment-new/x",
            "threads/env-1/thr-1/git-confirm?confirmAction=push",
            "threads/env-1/thr-1/Git%2DConfirm%2F?confirmAction=push",
            "threads/env-1/x%ZZ/git%2Dconfirm?confirmAction=push",
            "threads/env-1/x%25/git%252Dconfirm?confirmAction=push",
            "threads/env-1/x%ZZ",
            "settings/auth",
            "settings/waitlist",
            "approve/req-1",
            "mesh-join/token-1",
            "web-login/sess-1",
            "oauth/callback?state=1",
            "oauth/connector-callback",
            "share-handoff?id=1",
            "expo-development-client?url=http://evil.example",
            "issues",
            "unknown/route",
            // Not the route it looks like.
            "threads@evil.example/env-1/thr-1",
            "user:pw@threads/env-1/thr-1",
            "threads:8443/env-1/thr-1",
            "threads.evil.example/x",
            "threads/../pair?pen=abc",
            "threads/%2e%2e/pair",
            "threads/%252e%252e/pair",
            "threads/..%2fpair",
            "threads/env-1/a%5Cb",
            "threads\\..\\pair",
        ] {
            for scheme in ["goat2", "goat"] {
                let href = format!("{scheme}://{path}");
                assert_eq!(classify_link(&href), UNSUPPORTED, "{href:?}");
            }
        }
        for href in [
            "goat2:threads/env-1/thr-1",
            "goat2:/threads/env-1/thr-1",
            "goat2-approve://threads/env-1/thr-1",
            "goat3://threads/env-1/thr-1",
        ] {
            assert_eq!(classify_link(href), UNSUPPORTED, "{href:?}");
        }
        for href in ["goat2\t:javascript:alert(1)", "java\tscript://threads/a/b"] {
            assert!(
                matches!(classify_link(href), LinkTarget::Blocked { .. }),
                "{href:?}"
            );
        }
    }

    #[test]
    fn web_email_thread_anchor() {
        assert_eq!(
            classify_link("https://a.b/c?d#e"),
            LinkTarget::Web {
                url: "https://a.b/c?d#e".into()
            }
        );
        assert_eq!(
            classify_link("mailto:me%40x.io?subject=hi"),
            LinkTarget::Email {
                address: "me@x.io".into()
            }
        );
        assert_eq!(
            classify_link("goat-thread://v1/thr_abc123"),
            LinkTarget::Thread {
                thread_id: "thr_abc123".into()
            }
        );
        assert_eq!(
            classify_link("t3-thread://v1/t-9"),
            LinkTarget::Thread {
                thread_id: "t-9".into()
            }
        );
        assert_eq!(classify_link("goat-thread://v2/x"), UNSUPPORTED);
        assert_eq!(
            classify_link("#install"),
            LinkTarget::Anchor {
                fragment: "install".into()
            }
        );
    }

    #[test]
    fn file_links_with_positions() {
        assert_eq!(
            classify_link("src/main.rs:42"),
            file("src/main.rs", Some(42), None, None)
        );
        assert_eq!(
            classify_link("src/main.rs:42:7"),
            file("src/main.rs", Some(42), Some(7), None)
        );
        assert_eq!(
            classify_link("src/main.rs:42-64"),
            file("src/main.rs", Some(42), None, Some(64))
        );
        assert_eq!(
            classify_link("src/main.rs#L10-L20"),
            file("src/main.rs", Some(10), None, Some(20))
        );
        assert_eq!(
            classify_link("src/main.rs#L10C5"),
            file("src/main.rs", Some(10), Some(5), None)
        );
        assert_eq!(
            classify_link("README.md"),
            file("README.md", None, None, None)
        );
        assert_eq!(
            classify_link("Makefile"),
            file("Makefile", None, None, None)
        );
        assert_eq!(
            classify_link("docs/My%20Folder/"),
            file("docs/My Folder/", None, None, None)
        );
        assert_eq!(
            classify_link("/Users/me/a.ts:3"),
            file("/Users/me/a.ts", Some(3), None, None)
        );
        assert_eq!(classify_link("./x"), file("./x", None, None, None));
        assert_eq!(
            classify_link("C:\\work\\a.rs:9"),
            file("C:\\work\\a.rs", Some(9), None, None)
        );
        assert_eq!(
            classify_link("C:%5Cwork%5Ca%26b.rs#L9"),
            file(r"C:\work\a&b.rs", Some(9), None, None)
        );
        assert_eq!(
            classify_link("c:%2Fa.rs"),
            file("c:/a.rs", None, None, None)
        );
        assert_eq!(classify_link("c:%41"), UNSUPPORTED);
        assert_eq!(
            classify_link("線性代數/考試.pdf"),
            file("線性代數/考試.pdf", None, None, None)
        );
        assert_eq!(
            classify_link("file:///Users/me/My%20File.md#L3"),
            file("/Users/me/My File.md", Some(3), None, None)
        );
        assert_eq!(
            classify_link("file:///C:/x/y.rs"),
            file("C:/x/y.rs", None, None, None)
        );
        assert_eq!(
            classify_link("file://server/share/a.txt"),
            file("\\\\server\\share\\a.txt", None, None, None)
        );
    }

    #[test]
    fn mixed_separator_unc_paths_are_network() {
        for href in [
            "/\\server\\share\\a.txt",
            "/%5Cserver%5Cshare%5Ca.txt",
            "file:/\\server/share/a.txt",
        ] {
            assert!(
                matches!(classify_link(href), LinkTarget::File { network: true, .. }),
                "{href:?} -> {:?}",
                classify_link(href)
            );
        }
        assert!(matches!(
            classify_link("/Users/me/a.txt"),
            LinkTarget::File { network: false, .. }
        ));
    }

    #[test]
    fn non_files_stay_relative() {
        // Like markdownLinks.ts: a slash-separated relative name is a workspace path.
        assert_eq!(
            classify_link("api/users"),
            file("api/users", None, None, None)
        );
        for href in ["?q=1", "/api/users", "tmp/.../a.rs", "me@example.com"] {
            assert!(
                matches!(classify_link(href), LinkTarget::Relative { .. }),
                "{href:?} -> {:?}",
                classify_link(href)
            );
        }
    }
}
