//! Any link that opens a page of the native apps, checked and split into what their route tables match.
//!
//! [super::parse_deep_link] gives typed targets for the few pages the core knows. The apps have many more, so this
//! answers for all of them: the decoded path, the query and the prompt of a link that passed every security check.
//! Whether a page with that path exists is the app's to say.

use std::collections::HashMap;

use url::{Url, form_urlencoded};

use super::parser::{
    ALLOWED_UNIVERSAL_HOSTS, DANGEROUS_SCHEMES, MAX_DEEP_LINK_URL_BYTES, blocked,
    contains_control_char, contains_encoded_backslash, contains_encoded_control_char,
    extract_raw_scheme, malformed, percent_decode_segment, validate_segment_safety,
};
use super::prompt::{read_prompt, split_prompt};
use super::routes::{route_segments_to_target, validate_relay_hint_str};
use super::{
    BlockedLinkReason, DeepLinkError, DeepLinkPrompt, DeepLinkTarget,
    MAX_THREAD_PROMPT_LINK_URL_BYTES,
};

/// The schemes any build of the apps registers. Which of them a build takes is the build's own check.
pub(crate) const APP_SCHEMES: &[&str] = &[
    "goat2",
    "goat2-native",
    "goat2-native-dev",
    "goat2-native-preview",
    "goat2-dev",
    "goat2-preview",
    "goat",
];

/// Pages that sign in, approve or belong to the system. They never open from a link.
const BLOCKED_HEADS: &[&str] = &[
    "approve",
    "mesh-join",
    "web-login",
    "oauth",
    "connect-onboarding",
    "expo-development-client",
    "expo-sharing",
];
/// Query parameters that name something. Folders, file names and prompts are texts.
const ID_PARAMS: &[&str] = &[
    "env",
    "environmentId",
    "environment_id",
    "rosterEnvironmentId",
    "machineId",
    "machine_id",
    "nodeId",
    "node_id",
    "bot",
    "botId",
    "bot_id",
    "task",
    "thread",
    "threadId",
    "requestId",
    "projectId",
    "message",
    "host",
    "filter",
    "id",
];
const BLOCKED_SETTINGS: &[&str] = &["auth", "waitlist"];

/// Longest repository or note path in one segment.
const MAX_NESTED_SEGMENT_BYTES: usize = 1024;

/// A link that passed the checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AppLink {
    /// The decoded path. Neither it nor a part of it is empty. A link that names a thread or a bot only in part is the path
    /// of its list.
    pub path: Vec<String>,
    /// The decoded query. The first value of a name counts.
    pub query: HashMap<String, String>,
    /// Path and query as they were written, for the same link under another scheme.
    pub address: String,
    /// A thread link says which computer it is on. The computer may go by another id than the app's.
    pub names_machine: bool,
    /// The prompt of a link to a thread. It is not in the query.
    pub prompt: Option<DeepLinkPrompt>,
}

/// Checks a link from outside the app and splits it. The prompt of a thread link is checked apart from the rest, as in
/// [super::parse_deep_link].
pub fn read_app_link(raw_url: &str) -> Result<AppLink, DeepLinkError> {
    if let Some(split) = split_prompt(raw_url)
        && let Ok(link) = read_strict(&split.url)
        && link.path.len() == 3
        && link.path[0] == "threads"
    {
        let (_, address) = address_of(raw_url.trim())?;
        return Ok(AppLink {
            prompt: read_prompt(&split.prompt),
            address,
            ..link
        });
    }
    read_strict(raw_url)
}

fn read_strict(raw_url: &str) -> Result<AppLink, DeepLinkError> {
    if raw_url.len() > MAX_THREAD_PROMPT_LINK_URL_BYTES {
        return Err(malformed("URL is too long"));
    }
    if has_control_char(raw_url) {
        return Err(blocked(
            BlockedLinkReason::UnsafeCharacters,
            "URL contains control characters",
        ));
    }
    let trimmed = raw_url.trim();
    let (is_web, address) = address_of(trimmed)?;
    let (raw_path, raw_query) = address.split_once('?').unwrap_or((&address, ""));
    let mut path = read_path(raw_path)?;
    let query = read_query(raw_query, is_web, &path[0])?;
    if raw_url.len() > MAX_DEEP_LINK_URL_BYTES && !(path == ["new"] && query.contains_key("prompt"))
    {
        return Err(malformed("URL is too long"));
    }
    let page = match path.iter().position(|segment| segment == "--") {
        Some(at) => &path[at + 1..],
        None => &path[..],
    };
    let page_head = page.first().cloned().unwrap_or_default();
    if is_blocked(&path)
        || is_blocked(page)
        || (is_web && [&path[0], &page_head].contains(&&"share-handoff".to_owned()))
    {
        return Err(blocked(
            BlockedLinkReason::ExternalApprovalForbidden,
            "this page never opens from a link",
        ));
    }
    let parsed = Url::parse(trimmed).map_err(|_| malformed("URL syntax could not be parsed"))?;
    if let Some(relay) = query.get("relay") {
        validate_relay_hint_str(relay)?;
    }
    let mut query = query;
    let machine = query.remove("machine").filter(|_| path[0] == "threads");
    if let Some(target) = known_target(&path, &parsed)? {
        path = path_of(target, &mut query).unwrap_or(path);
    }
    let names_machine = machine.is_some();
    if let Some(machine) = machine
        && matches!(path.len(), 2 | 3)
        && !path.iter().any(String::is_empty)
        && let Some(thread) = path.pop()
    {
        path = vec!["threads".into(), machine, thread];
    }
    if is_incomplete(&path) {
        path.truncate(1);
        if path[0] == "bot" {
            path[0] = "bots".into();
        }
    }
    // In front of the name of a file it would make the path absolute.
    if path.iter().any(String::is_empty) {
        return Err(malformed("URL has an empty segment"));
    }
    Ok(AppLink {
        path,
        query,
        address,
        names_machine,
        prompt: None,
    })
}

/// Whether the link is a web link, and what follows its scheme, or its host for a web link, up to the fragment.
fn address_of(url: &str) -> Result<(bool, String), DeepLinkError> {
    let scheme = extract_raw_scheme(url)?;
    let rest = &url[scheme.len() + 1..];
    let scheme = scheme.to_ascii_lowercase();
    if scheme == "goat2-approve" {
        return Err(blocked(
            BlockedLinkReason::ExternalApprovalForbidden,
            "approval links open only in the scanner",
        ));
    }
    if DANGEROUS_SCHEMES.contains(&scheme.as_str()) {
        return Err(blocked(
            BlockedLinkReason::DangerousScheme,
            "dangerous URL scheme",
        ));
    }
    let is_web = scheme == "https";
    if !is_web && !APP_SCHEMES.contains(&scheme.as_str()) {
        return Err(blocked(
            BlockedLinkReason::UnsupportedScheme,
            "URL scheme is not supported",
        ));
    }
    let Some(rest) = rest.strip_prefix("//") else {
        return Err(malformed("URL must use hierarchical `://` syntax"));
    };
    let rest = rest.split('#').next().unwrap_or_default();
    let (path, query) = match rest.split_once('?') {
        Some((path, query)) => (path, Some(query)),
        None => (rest, None),
    };
    let head = path.split('/').next().unwrap_or_default();
    if head.contains('@') {
        return Err(blocked(
            BlockedLinkReason::MalformedTarget,
            "URL userinfo is forbidden",
        ));
    }
    let path = if is_web {
        let host = head.strip_suffix(":443").unwrap_or(head);
        if !ALLOWED_UNIVERSAL_HOSTS.contains(&host.to_ascii_lowercase().as_str()) {
            return Err(blocked(
                BlockedLinkReason::UntrustedHost,
                "web link host is not allowlisted",
            ));
        }
        &path[head.len()..]
    } else if head.contains(':') {
        return Err(blocked(
            BlockedLinkReason::MalformedTarget,
            "custom ports are forbidden",
        ));
    } else {
        path
    };
    if is_web && path.contains("//") {
        return Err(malformed("web link has an empty segment"));
    }
    let path = path.trim_matches('/');
    Ok((
        is_web,
        match query {
            Some(query) if !query.is_empty() => format!("{path}?{query}"),
            _ => path.to_owned(),
        },
    ))
}

fn read_path(raw_path: &str) -> Result<Vec<String>, DeepLinkError> {
    if raw_path.is_empty() {
        return Err(malformed("URL has no page"));
    }
    if raw_path.contains('\\') || contains_encoded_backslash(raw_path) {
        return Err(traversal("URL contains a backslash"));
    }
    let raw: Vec<&str> = raw_path.split('/').collect();
    // The name of a page needs no escapes. Written with some it hides what the link opens.
    if raw[0].contains('%') {
        return Err(blocked(
            BlockedLinkReason::UnsafeCharacters,
            "the page of the URL is hidden behind escapes",
        ));
    }
    let mut path = Vec::with_capacity(raw.len());
    for (index, segment) in raw.iter().enumerate() {
        let decoded = percent_decode_segment(segment)?;
        if has_control_char(&decoded) {
            return Err(blocked(
                BlockedLinkReason::UnsafeCharacters,
                "URL path contains control characters",
            ));
        }
        // A repository (`group/app`) and a note in a folder are one segment with slashes in it. No other place takes one.
        let may_nest = match path.first().map(String::as_str) {
            Some("pull-requests") => index == 3 && raw.len() == 5,
            Some("notes") => index == 2 && raw.len() == 3,
            _ => false,
        };
        if may_nest && decoded.contains('/') {
            if decoded.len() > MAX_NESTED_SEGMENT_BYTES {
                return Err(malformed("path segment is too long"));
            }
            for part in decoded.split('/') {
                validate_segment_safety(part)?;
            }
        } else if !decoded.is_empty() {
            validate_segment_safety(&decoded)?;
        }
        path.push(if index == 0 {
            decoded.to_ascii_lowercase()
        } else {
            decoded
        });
    }
    Ok(path)
}

fn read_query(
    raw_query: &str,
    is_web: bool,
    head: &str,
) -> Result<HashMap<String, String>, DeepLinkError> {
    let mut query = HashMap::new();
    for (name, value) in form_urlencoded::parse(raw_query.as_bytes()) {
        // The prompt of a new thread is free text and may have lines.
        let is_unsafe = if head == "new" && name == "prompt" {
            has_control_char(&value.replace(['\n', '\r', '\t'], ""))
        } else {
            [&name, &value].into_iter().any(|text| {
                // The page behind a web link may decode what it gets once more.
                has_control_char(text) || (is_web && hides_encoded_control(text))
            })
        };
        if is_unsafe {
            return Err(blocked(
                BlockedLinkReason::UnsafeCharacters,
                "URL query contains control characters",
            ));
        }
        if head == "threads" && name == "machine" {
            // A name the app cannot use counts as none: such a link opens the list.
            if let Some(machine) = machine_name(&value) {
                query.entry(name.into_owned()).or_insert(machine);
            }
            continue;
        }
        // A folder on Windows and free text hold backslashes. An id never does.
        if value.contains('\\') && ID_PARAMS.contains(&&*name) {
            return Err(traversal("URL contains a backslash"));
        }
        query
            .entry(name.into_owned())
            .or_insert_with(|| value.into_owned());
    }
    Ok(query)
}

fn hides_encoded_control(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    contains_encoded_control_char(text) || lower.contains("%c2%8") || lower.contains("%c2%9")
}

fn machine_name(raw: &str) -> Option<String> {
    let name = raw.trim();
    let is_usable = !matches!(name, "" | "." | "..")
        && !name.contains(|c: char| c == '/' || c == '\\' || c.is_whitespace());
    is_usable.then(|| name.to_owned())
}

/// The typed target, when the core knows the page. An error only when it refuses the link for its safety: a page the core
/// does not know is still one the apps may have.
fn known_target(path: &[String], parsed: &Url) -> Result<Option<DeepLinkTarget>, DeepLinkError> {
    if path.iter().any(String::is_empty) {
        return Ok(None);
    }
    match route_segments_to_target(&path[0], &path[1..], parsed) {
        Ok(target) => Ok(Some(target)),
        Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget | BlockedLinkReason::UnsupportedScheme,
            ..
        }) => Ok(None),
        Err(DeepLinkError::Malformed { .. } | DeepLinkError::Contract(_)) => Ok(None),
        Err(refused) => Err(refused),
    }
}

/// The path the apps know for a target that has more than one spelling.
fn path_of(target: DeepLinkTarget, query: &mut HashMap<String, String>) -> Option<Vec<String>> {
    match target {
        DeepLinkTarget::Thread {
            environment_id,
            thread_id,
            ..
        } => Some(vec!["threads".into(), environment_id, thread_id]),
        DeepLinkTarget::Bot {
            environment_id: Some(environment_id),
            bot_id: Some(bot_id),
            ..
        } => Some(vec!["bot".into(), environment_id, bot_id]),
        DeepLinkTarget::Bot {
            environment_id,
            bot_id,
            ..
        } if environment_id.is_some() || bot_id.is_some() => {
            query.extend(bot_id.map(|id| ("botId".into(), id)));
            query.extend(environment_id.map(|id| ("rosterEnvironmentId".into(), id)));
            Some(vec!["bot".into()])
        }
        DeepLinkTarget::Approval { .. } => Some(vec!["inbox".into()]),
        _ => None,
    }
}

fn is_blocked(path: &[String]) -> bool {
    let is = |index: usize, known: &[&str]| {
        path.get(index)
            .is_some_and(|segment| known.contains(&segment.to_ascii_lowercase().as_str()))
    };
    is(0, BLOCKED_HEADS) || (is(0, &["settings"]) && is(1, BLOCKED_SETTINGS))
}

/// Whether a thread or bot link leaves out what it opens.
fn is_incomplete(path: &[String]) -> bool {
    let is_empty = |index: usize| path.get(index).is_some_and(String::is_empty);
    match path[0].as_str() {
        "threads" => path.len() == 2 || is_empty(1) || is_empty(2),
        "bots" => path.len() == 2 || is_empty(1) || is_empty(2),
        "bot" => is_empty(1) || is_empty(2),
        _ => false,
    }
}

/// Line and paragraph separators break a line as a newline does.
fn has_control_char(text: &str) -> bool {
    contains_control_char(text) || text.contains(['\u{2028}', '\u{2029}'])
}

fn traversal(detail: &str) -> DeepLinkError {
    blocked(BlockedLinkReason::PathTraversal, detail)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_link_gives_the_path_the_apps_match() {
        const OPENS: &str = "goat2://inbox inbox
            goat2-preview:///Library library
            goat2-native-preview://threads/ threads
            https://trygoat.ai:443/bots#top bots
            goat2://threads/env%201/t-9/files/src/a%20b.kt?line=12 threads|env 1|t-9|files|src|a b.kt
            goat2://threads/env-1/a%25b threads|env-1|a%b
            goat2://thread/env-1/t-9 threads|env-1|t-9
            goat2://threads/env-1 threads
            goat2://threads//t-9/files threads
            goat2://threads/t-9?machine=mac threads|mac|t-9
            goat2://threads/env/t-9?machine=mac threads|mac|t-9
            goat2://threads/t-9?machine=a%5Cb threads
            goat2://bots/env-1 bots
            goat2://bot//ops bots
            goat2://bots?env=env-1 bot
            goat2://bot/env-1/ops/task-1 bot|env-1|ops
            goat2://approvals/env-1/req-1 inbox
            goat2://share-handoff?id=h-1 share-handoff
            goat2://no-such-page no-such-page
            goat2://notes/env-1/folder%2Fnote.md notes|env-1|folder/note.md
            https://goat.si/pull-requests/env/p1/group%2Fsub%2fapp/7 pull-requests|env|p1|group/sub/app|7";
        for line in OPENS.lines() {
            let (url, path) = line.trim().split_once(' ').expect(line);
            assert_eq!(read_app_link(url).expect(url).path.join("|"), path, "{url}");
        }
    }

    #[test]
    fn a_link_keeps_its_query_its_address_and_its_prompt() {
        let read = |url: &str| read_app_link(url).expect(url);
        let link = read("https://app.goat.si/new/?cwd=%2Frepo+a&cwd=x&prompt=100%25%0A%5C#end");
        assert_eq!(link.address, "new?cwd=%2Frepo+a&cwd=x&prompt=100%25%0A%5C");
        assert_eq!(
            (&*link.query["cwd"], &*link.query["prompt"]),
            ("/repo a", "100%\n\\")
        );
        assert_eq!(
            read("goat2://threads/pc/t/files?cwd=C%3A%5Ca").query["cwd"],
            "C:\\a"
        );
        assert_eq!(read("goat2://bots?env=e").query["rosterEnvironmentId"], "e");

        let link = read("https://goat.si/threads/t-9?machine=mac&prompt=a%0Ab");
        assert!(link.names_machine && !link.query.contains_key("prompt"));
        assert!(matches!(link.prompt, Some(DeepLinkPrompt::Text { text, .. }) if text == "a\nb"));
        assert_eq!(link.address, "threads/t-9?machine=mac&prompt=a%0Ab");

        let long = "a".repeat(MAX_DEEP_LINK_URL_BYTES);
        for (page, opens) in [
            ("new?prompt", true),
            ("new?cwd", false),
            ("inbox?prompt", false),
        ] {
            assert_eq!(
                read_app_link(&format!("goat2://{page}={long}")).is_ok(),
                opens,
                "{page}"
            );
        }
    }

    #[test]
    fn a_link_that_is_not_safe_opens_nothing() {
        const PATHS: &str = r"/ approve/req-1 %61pprove/req-1 %70air x/--/approve/req-1 mesh-join?code=a web-login
            oauth/callback?state=s OAuth/connector-callback settings/auth settings/Waitlist/ expo-sharing?uri=x
            expo-development-client/?url=x connect-onboarding threads/env-1/../secret threads/./t-1
            threads/env-1/t-1/files/%2e%2e/secret threads/env-1/t-1/files/.%2e/secret threads/env-1/%252e%252e
            threads/env-1/t%2F1 threads/env-1%2ft-1 threads/env-1\t-1 threads/env-1/t%5C1 threads/env-1/t-1%00
            threads/env-1/t-1%2500 threads/env-1/t-1%C2%85 threads/env-1/t-1%E2%80%A8 threads/env-1/t-1%zz
            threads/env-1?machine=a%0Ab inbox?q=%0aevil bot?botId=a%5Cb new?prompt=bad%C2%85text
            pair?relay=http%3A%2F%2Fevil.test pair?relay=https%3A%2F%2Fu%3Ap%40evil.test
            settings/environment-new?relay=javascript%3Aalert(1) pull-requests/env%2Fx/p/a%2Fb/7
            pull-requests/env/p/..%2Fa/7 pull-requests/env/p/a%2F%2Fb/7 pull-requests/env/p/a%2Fb/7/files
            notes/env/..%2Fa.md notes/env%2Fa/b.md threads/e/t/files//etc/passwd settings//usage";
        const URLS: &str = "goat2:inbox goat2-approve://inbox javascript:alert(1) javascript://inbox file:///etc/passwd
            other://inbox http://app.goat.si/inbox goat2://user@threads/env/t goat2://threads:8443/env/t
            https://goat.si.evil.com/inbox https://evil.goat.si/inbox https://app.goat.si:8443/inbox
            https://user:pw@app.goat.si/inbox https://app.goat.si@evil.com/inbox https://pair.goat.si/inbox
            https://app.goat.si//inbox https://app.goat.si/threads/env-1//t-1 https://app.goat.si/inbox?q=%250a
            https://app.goat.si/share-handoff?id=a https://app.goat.si/x/--/share-handoff";
        let on = |site: &'static str| {
            PATHS
                .split_whitespace()
                .map(move |path| format!("{site}{path}"))
        };
        let urls = URLS.split_whitespace().map(str::to_owned);
        let broken =
            ["", "goat2://", "goat2://inbox\n", "goat2://in\u{2028}box"].map(str::to_owned);
        for url in on("goat2://")
            .chain(on("https://app.goat.si/"))
            .chain(urls)
            .chain(broken)
        {
            assert!(read_app_link(&url).is_err(), "{url:?} must not open");
        }
    }
}
