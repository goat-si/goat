//! PRD Part 4-2 2.1/2.2: the host's fail-closed check of a URL an agent asks a tab to load, and the origins no agent
//! tab may drive.
//!
//! The desktop, the headless browser and the Chrome extension each parse URLs their own way, and an address two
//! parsers read differently is how an obfuscated host slips past a blocked host or an internal-address rule. So before
//! an open, navigate or fetch leaves the host, the URL the agent wrote must already be in one plain form, judged from
//! its raw text rather than from a parser's repair of it:
//! - http(s), a scheme-less address such as `localhost:3000` or `example.com/docs` (the desktop adds the scheme,
//!   apps/desktop/src/preview/previewUrl.ts), `about:blank`, or the desktop's local preview scheme; every other
//!   scheme (javascript:, data:, file:, blob:, chrome:, chrome-extension:, view-source:, ...) is refused;
//! - no `user:password@`, no percent-encoded, backslashed or blank host, no leading, trailing or empty dot label, no
//!   IPv4 address written in octal, hex, one integer or fewer than four parts, no IPv6 zone id, and a host that IDNA
//!   accepts and leaves as written: an ASCII host comes out of the parser unchanged but for case, and an
//!   international host reads back as itself (no soft hyphens, zero-width or full-width characters folded away).
//!
//! A scheme-less address is also checked against the person's blocked hosts in the form the desktop opens it
//! (http for loopback, https otherwise): the shared host matcher cannot read `host:port` without a scheme.
//!
//! Browser extension stores and password-manager web vaults (origin tier A) are refused as targets, and a tab whose
//! last reported page is one takes only a status, a close or a navigation elsewhere: an agent never drives or reads
//! them, and a read whose reply comes back from one is withheld.

use super::*;
use goat2_contracts::blocked_browser_hosts::url_is_blocked;
use unicode_normalization::UnicodeNormalization;
use url::{Host, Url};

/// Local file previews the desktop serves to its own tabs (apps/desktop/src/preview/localPreviewScheme.ts).
const LOCAL_PREVIEW_SCHEME: &str = "goat2-local-preview";

/// Hosts (each with its subdomains) and path prefixes no agent tab may drive: extension stores, then password-manager
/// web vaults. An empty prefix covers the whole host.
const TIER_A_ORIGINS: &[(&str, &str)] = &[
    ("chromewebstore.google.com", ""),
    ("chrome.google.com", "/webstore"),
    ("microsoftedge.microsoft.com", "/addons"),
    ("addons.mozilla.org", ""),
    ("addons.opera.com", ""),
    ("passwords.google.com", ""),
    ("passwords.google", ""),
    ("vault.bitwarden.com", ""),
    ("vault.bitwarden.eu", ""),
    ("my.1password.com", ""),
    ("my.1password.eu", ""),
    ("my.1password.ca", ""),
    ("start.1password.com", ""),
    ("lastpass.com", "/vault"),
    ("keepersecurity.com", "/vault"),
    ("keepersecurity.eu", "/vault"),
    ("app.dashlane.com", ""),
    ("pass.proton.me", ""),
];

/// Why an agent may not load this URL, or None when it is in the one plain form.
pub(in crate::screen) fn problem(raw: &str) -> Option<&'static str> {
    if raw.is_empty() || raw.trim() != raw {
        return Some("The URL is empty or starts or ends with whitespace");
    }
    if raw.eq_ignore_ascii_case("about:blank") {
        return None;
    }
    match split_scheme(raw) {
        Some((scheme, rest)) if rest.starts_with("//") => match scheme.as_str() {
            "http" | "https" => authority_problem(&rest[2..]),
            LOCAL_PREVIEW_SCHEME => local_preview_problem(&rest[2..]),
            _ => Some(SCHEME),
        },
        // `localhost:3000` or `example.com:8080/x`: a host and port the desktop opens over http(s).
        Some((scheme, rest))
            if (scheme == "localhost" || scheme.contains('.'))
                && rest.starts_with(|c: char| c.is_ascii_digit()) =>
        {
            authority_problem(raw)
        }
        Some(_) => Some(SCHEME),
        None => authority_problem(raw),
    }
}

const SCHEME: &str = "Only http(s) addresses (or about:blank) may be opened; javascript:, data:, file:, blob:, browser-internal and extension schemes are refused";

/// The scheme (lowercased) and the text after its colon, when the URL starts with one.
fn split_scheme(raw: &str) -> Option<(String, &str)> {
    let colon = raw.find(':')?;
    let scheme = &raw[..colon];
    let mut chars = scheme.chars();
    let starts_alpha = chars.next().is_some_and(|c| c.is_ascii_alphabetic());
    (starts_alpha && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.')))
        .then(|| (scheme.to_ascii_lowercase(), &raw[colon + 1..]))
}

/// Checks the authority (host and port) at the start of `rest`.
fn authority_problem(rest: &str) -> Option<&'static str> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..end];
    if authority.is_empty() {
        return Some("The URL has no host");
    }
    if authority.contains('@') {
        return Some("A user:password@ part is not allowed in the URL");
    }
    if authority.contains('\\')
        || authority
            .chars()
            .any(|c| c.is_whitespace() || c.is_control())
    {
        return Some("The URL host contains a backslash, a space or a control character");
    }
    let (host, port) = if authority.starts_with('[') {
        let Some(close) = authority.find(']') else {
            return Some("The URL has an unclosed IPv6 address");
        };
        (&authority[..=close], &authority[close + 1..])
    } else {
        match authority.find(':') {
            Some(colon) => (&authority[..colon], &authority[colon..]),
            None => (authority, ""),
        }
    };
    if !port.is_empty() {
        let digits = &port[1..];
        let valid = port.starts_with(':')
            && (1..=5).contains(&digits.len())
            && digits.bytes().all(|b| b.is_ascii_digit())
            && digits.parse::<u32>().is_ok_and(|n| n <= 65535);
        if !valid {
            return Some("The URL port must be one decimal number up to 65535");
        }
    }
    if host.contains('%') {
        return Some(if host.starts_with('[') {
            "An IPv6 zone id (%) is not allowed in the URL"
        } else {
            "A percent-encoded host is not allowed in the URL"
        });
    }
    if host.is_empty() {
        return Some("The URL has no host");
    }
    if host.starts_with('[') {
        return match parse_host(host) {
            Some(Host::Ipv6(_)) => None,
            _ => Some("The URL has a malformed IPv6 address"),
        };
    }
    if host.starts_with('.') || host.ends_with('.') || host.contains("..") {
        return Some("The URL host starts or ends with a dot or has an empty label");
    }
    let last_label = host.rsplit('.').next().unwrap_or(host);
    if is_numeric_label(last_label) && !is_dotted_quad(host) {
        return Some(
            "An IPv4 address must be four decimal numbers (no octal, hex, single integer or short form)",
        );
    }
    let Some(parsed) = parse_host(host) else {
        return Some("The URL host is not a valid domain name (IDNA failed)");
    };
    if host.is_ascii() {
        // Anything the parser changed beyond case is a form another parser may read differently.
        if parsed.to_string() != host.to_ascii_lowercase() {
            return Some("The URL host is not in its plain form");
        }
    } else {
        // An international name must read back as written: IDNA drops soft hyphens and zero-width characters and
        // folds full-width, circled or other compatibility forms (and full-width digits into an address).
        let Host::Domain(ascii) = parsed else {
            return Some("The URL host uses full-width or look-alike characters");
        };
        let written: String = host.nfc().collect::<String>().to_lowercase();
        if url::quirks::domain_to_unicode(&ascii) != written {
            return Some("The URL host uses invisible, full-width or look-alike characters");
        }
    }
    None
}

fn local_preview_problem(rest: &str) -> Option<&'static str> {
    let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let token = &rest[..end];
    let plain = token.len() == 48
        && token
            .bytes()
            .all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    (!plain).then_some("The local preview address is malformed")
}

fn parse_host(host: &str) -> Option<Host<String>> {
    Url::parse(&format!("http://{host}/"))
        .ok()
        .and_then(|url| url.host().map(|h| h.to_owned()))
}

/// A label a WHATWG parser reads as a number, so the whole host as an IPv4 address.
fn is_numeric_label(label: &str) -> bool {
    let hex = label
        .strip_prefix("0x")
        .or_else(|| label.strip_prefix("0X"));
    match hex {
        Some(digits) => digits.bytes().all(|b| b.is_ascii_hexdigit()),
        None => !label.is_empty() && label.bytes().all(|b| b.is_ascii_digit()),
    }
}

fn is_dotted_quad(host: &str) -> bool {
    let parts: Vec<&str> = host.split('.').collect();
    parts.len() == 4
        && parts.iter().all(|part| {
            (1..=3).contains(&part.len())
                && part.bytes().all(|b| b.is_ascii_digit())
                && (part.len() == 1 || !part.starts_with('0'))
                && part.parse::<u16>().is_ok_and(|n| n <= 255)
        })
}

/// The address as the desktop opens it: a scheme-less one gets http for a loopback host and https otherwise
/// (apps/desktop/src/preview/previewUrl.ts normalizePreviewUrl).
pub(in crate::screen) fn normalized(raw: &str) -> String {
    let has_scheme = raw.eq_ignore_ascii_case("about:blank")
        || split_scheme(raw).is_some_and(|(scheme, rest)| {
            rest.starts_with("//") || !(scheme == "localhost" || scheme.contains('.'))
        });
    if has_scheme {
        return raw.to_owned();
    }
    let end = raw.find(['/', '?', '#']).unwrap_or(raw.len());
    let authority = raw[..end].to_ascii_lowercase();
    let host = if authority.starts_with('[') {
        authority
            .split(']')
            .next()
            .map(|h| format!("{h}]"))
            .unwrap_or_default()
    } else {
        authority.split(':').next().unwrap_or("").to_owned()
    };
    let loopback = host == "localhost"
        || host.ends_with(".localhost")
        || host.starts_with("127.")
        || host
            .parse::<std::net::Ipv4Addr>()
            .is_ok_and(|ip| ip.is_unspecified())
        || host
            .strip_prefix('[')
            .and_then(|s| s.strip_suffix(']'))
            .and_then(|s| s.parse::<std::net::Ipv6Addr>().ok())
            .is_some_and(|ip| ip.is_loopback() || ip.is_unspecified());
    format!("{}://{raw}", if loopback { "http" } else { "https" })
}

/// Decodes %XX escapes so a vault path cannot hide behind an escaped letter.
fn percent_decoded(path: &str) -> String {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%'
            && let (Some(hi), Some(lo)) = (
                bytes.get(i + 1).copied().and_then(hex),
                bytes.get(i + 2).copied().and_then(hex),
            )
        {
            out.push((hi * 16 + lo) as u8);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether this page is an extension store or a password-manager vault (tier A). Scheme-less addresses are read
/// as https.
pub(in crate::screen) fn is_tier_a(raw: &str) -> bool {
    let parsed = Url::parse(raw)
        .ok()
        .filter(|u| matches!(u.scheme(), "http" | "https"))
        .or_else(|| Url::parse(&format!("https://{raw}")).ok());
    let Some(url) = parsed else {
        return false;
    };
    let Some(host) = url.host_str() else {
        return false;
    };
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    let path = percent_decoded(url.path()).to_ascii_lowercase();
    TIER_A_ORIGINS.iter().any(|(rule, prefix)| {
        let host_matches = host == *rule
            || host
                .strip_suffix(rule)
                .is_some_and(|sub| sub.ends_with('.'));
        let path_matches = prefix.is_empty()
            || path
                .strip_prefix(prefix)
                .is_some_and(|rest| rest.is_empty() || rest.starts_with('/'));
        host_matches && path_matches
    })
}

/// The URL an open, navigate or fetch would load.
fn target_url(request: &ScreenTabRequest) -> Option<&str> {
    match request {
        ScreenTabRequest::Open { url }
        | ScreenTabRequest::OpenWithProfile { url, .. }
        | ScreenTabRequest::OpenInEngine { url, .. }
        | ScreenTabRequest::Navigate { url, .. }
        | ScreenTabRequest::Fetch { url, .. } => Some(url.as_str()),
        _ => None,
    }
}

/// The refusal for a call that would load a URL out of plain form, a person-blocked host or a tier A page, or act on
/// a tab whose last reported page is tier A; None otherwise.
pub(super) fn refusal(
    request: &ScreenTabRequest,
    tab_url: Option<&str>,
    blocked_hosts: &[String],
) -> Option<Value> {
    if let Some(url) = target_url(request) {
        if let Some(problem) = problem(url) {
            return Some(json!({"error":{
                "code":"restricted_url",
                "message":format!("{problem}; nothing was sent."),
                "nextStep":"Pass a plain address such as https://example.com/path or localhost:3000: no user:password@ part, no percent-encoded host, no leading or trailing dot, and an IPv4 address only as four decimal numbers.",
                "effectStarted":false,
                "nothingSent":true
            }}));
        }
        let opened = normalized(url);
        if url_is_blocked(&opened, blocked_hosts) {
            return Some(super::blocked_host::blocked(&opened, blocked_hosts));
        }
        if is_tier_a(&opened) {
            return Some(tier_a_refusal());
        }
    }
    let stays_allowed = matches!(
        request,
        ScreenTabRequest::Close { .. }
            | ScreenTabRequest::Navigate { .. }
            | ScreenTabRequest::Status { .. }
    );
    (!stays_allowed && tab_url.is_some_and(is_tier_a)).then(tier_a_refusal)
}

fn tier_a_refusal() -> Value {
    json!({"error":{
        "code":"restricted_url",
        "message":"Browser extension stores and password-manager vaults are closed to agents; nothing was sent.",
        "nextStep":"Ask the person to do this step themselves. You may navigate this tab elsewhere or close it.",
        "effectStarted":false,
        "nothingSent":true
    }})
}

/// A read whose reply came back from a tier A page (the tab moved there since GOAT last saw it): its content is
/// withheld. The read changed nothing.
pub(super) fn withheld_read(method: TabMethod, reply: &Value) -> Option<Value> {
    let reads_content = !method.effecting()
        && !matches!(
            method,
            TabMethod::Status | TabMethod::SelectTab | TabMethod::ListTabs | TabMethod::Fetch
        );
    (reads_content && verified_url_of(reply).is_some_and(is_tier_a)).then(|| {
        json!({"error":{
            "code":"restricted_url",
            "message":"The tab is on a browser extension store or password-manager vault; what this read returned was withheld.",
            "nextStep":"Ask the person to do this step themselves. You may navigate this tab elsewhere or close it.",
            "effectStarted":false
        }})
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_addresses_pass() {
        for url in [
            "https://example.com/",
            "http://Example.COM:8080/a?b=c d#e",
            "https://xn--bcher-kva.example/",
            "https://b\u{fc}cher.example/",
            "http://127.0.0.1:3000/",
            "http://0.0.0.0:8000/",
            "http://[::1]:3000/",
            "http://[::ffff:127.0.0.1]/",
            "localhost:3000",
            "localhost",
            "app.test:5173/x",
            "127.0.0.1:8080/api",
            "example.com/docs",
            "about:blank",
            "ABOUT:BLANK",
            "https://my_host.example/",
            "goat2-local-preview://0123456789abcdef0123456789abcdef0123456789abcdef/index.html",
        ] {
            assert_eq!(problem(url), None, "{url}");
        }
    }

    #[test]
    fn obfuscated_and_foreign_forms_are_refused() {
        for url in [
            "",
            " https://example.com/",
            "https://example.com/ ",
            "javascript:alert(1)",
            "JavaScript:alert(1)",
            "javascript:1",
            "data:text/html,hi",
            "file:///etc/passwd",
            "blob:https://example.com/uuid",
            "chrome://settings",
            "chrome-extension://abc/page.html",
            "view-source:https://example.com/",
            "about:config",
            "ftp://example.com/",
            "ws://example.com/",
            "myhost:3000",
            "https://user:pass@example.com/",
            "https://user@example.com/",
            "https://example.com@evil.example/",
            "https://evil.example\\@good.example/",
            "http://%6c%6f%63%61%6c%68%6f%73%74/",
            "http://exa%2Emple.com/",
            "https://.example.com/",
            "https://example.com./",
            "https://example..com/",
            "http://0177.0.0.1/",
            "http://0x7f.0.0.1/",
            "http://0x7f000001/",
            "http://2130706433/",
            "http://127.1/",
            "http://127.0.0.01/",
            "http://1.2.3.4.5/",
            "http://0x/",
            "http://[fe80::1%25en0]/",
            "http://[fe80::1%en0]/",
            "http://[::1/",
            "http://[zz::1]/",
            "http://:80/",
            "http://example.com:99999/",
            "http://example.com:/",
            "http://example.com:80:80/",
            "http://exa mple.com/",
            "https://xn--a/",
            "http://\u{ff11}\u{ff12}\u{ff17}.0.0.1/",
            "https://example\u{3002}com/",
            "https://exa\u{AD}mple.com/",
            "https://exa\u{200B}mple.com/",
            "https://exa\u{2060}mple.com/",
            "https://\u{FEFF}example.com/",
            "https://\u{24D4}\u{24E7}\u{24D0}\u{24DC}\u{24DF}\u{24DB}\u{24D4}.com/",
            "https://\u{FF45}xample.com/",
            "goat2-local-preview://not-a-token/",
        ] {
            assert!(problem(url).is_some(), "{url:?} should be refused");
        }
    }

    #[test]
    fn scheme_less_addresses_are_normalized_like_the_desktop_opens_them() {
        for (raw, want) in [
            ("localhost:3000", "http://localhost:3000"),
            ("app.localhost:5173/x", "http://app.localhost:5173/x"),
            ("127.0.0.1:8080/api", "http://127.0.0.1:8080/api"),
            ("example.com/docs", "https://example.com/docs"),
            ("blocked.example:443/x", "https://blocked.example:443/x"),
            ("https://example.com/", "https://example.com/"),
            ("about:blank", "about:blank"),
        ] {
            assert_eq!(normalized(raw), want, "{raw}");
        }
    }

    #[test]
    fn tier_a_origins_are_matched_by_host_and_path() {
        for url in [
            "https://chromewebstore.google.com/detail/x",
            "https://chrome.google.com/webstore/detail/x",
            "https://chrome.google.com/webstore",
            "https://addons.mozilla.org/en-US/firefox/",
            "https://vault.bitwarden.com/#/vault",
            "https://my.1password.com/home",
            "https://lastpass.com/vault/",
            "https://www.lastpass.com/vault/",
            "https://passwords.google.com/",
            "chromewebstore.google.com/detail/x",
            "https://lastpass.com/%76ault/",
            "https://chrome.google.com/%77ebstore/detail/x",
        ] {
            assert!(is_tier_a(url), "{url} is tier A");
        }
        for url in [
            "https://chrome.google.com/webstorefront",
            "https://www.google.com/chrome/",
            "https://lastpass.com/pricing",
            "https://support.1password.com/",
            "https://bitwarden.com/help/",
            "https://example.com/",
            "about:blank",
        ] {
            assert!(!is_tier_a(url), "{url} is not tier A");
        }
    }

    #[test]
    fn refusal_covers_targets_and_fences_tier_a_tabs_except_status_close_and_navigate() {
        use goat2_contracts::ThreadId;
        use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenTabHistoryDirection};
        let tab = ScreenTabRef {
            thread_id: ThreadId::new("env:t"),
            tab_id: ScreenRelayTabId::new("tab").unwrap(),
            generation: 1,
        };
        let url = |u: &str| ScreenRelayUrl::new(u).unwrap();
        let code = |r: &ScreenTabRequest, page: Option<&str>| {
            refusal(r, page, &[]).map(|v| {
                (
                    v["error"]["code"].clone(),
                    v["error"]["nothingSent"].clone(),
                )
            })
        };
        let refused = Some((json!("restricted_url"), json!(true)));
        let open = |u: &str| ScreenTabRequest::Open { url: url(u) };
        assert_eq!(code(&open("http://0x7f.1/"), None), refused);
        let navigate = |u: &str| ScreenTabRequest::Navigate {
            tab_ref: tab.clone(),
            url: url(u),
        };
        assert_eq!(code(&navigate("javascript:alert(1)"), None), refused);
        assert_eq!(code(&open("https://addons.mozilla.org/"), None), refused);
        assert_eq!(code(&open("https://example.com/"), None), None);

        let vault = Some("https://vault.bitwarden.com/#/vault");
        let back = ScreenTabRequest::History {
            tab_ref: tab.clone(),
            direction: ScreenTabHistoryDirection::Back,
        };
        assert_eq!(
            code(&back, vault),
            refused,
            "a tab on a vault takes no other call"
        );
        let status = ScreenTabRequest::Status {
            tab_ref: tab.clone(),
        };
        assert_eq!(
            code(&status, vault),
            None,
            "status (url and title) stays allowed"
        );
        assert_eq!(
            code(
                &ScreenTabRequest::Close {
                    tab_ref: tab.clone(),
                    by_person: None,
                },
                vault
            ),
            None
        );
        assert_eq!(
            code(&navigate("https://example.com/"), vault),
            None,
            "navigating away stays allowed"
        );
        assert_eq!(code(&back, Some("https://example.com/")), None);

        // The shared host matcher cannot read host:port without a scheme; the normalized form is checked too.
        let blocked = vec!["blocked.example".to_owned()];
        let open_blocked = open("blocked.example:443/x");
        assert_eq!(
            refusal(&open_blocked, None, &blocked).unwrap()["error"]["code"],
            "blocked_host"
        );
        assert_eq!(refusal(&open_blocked, None, &[]), None);

        let observed_vault =
            json!({"url": "https://vault.bitwarden.com/#/vault", "text": "secret rows"});
        assert_eq!(
            withheld_read(TabMethod::Observe, &observed_vault).unwrap()["error"]["code"],
            "restricted_url"
        );
        assert_eq!(withheld_read(TabMethod::Status, &observed_vault), None);
        assert_eq!(
            withheld_read(TabMethod::Click, &observed_vault),
            None,
            "an effect that landed is not refused"
        );
        assert_eq!(
            withheld_read(TabMethod::Observe, &json!({"url": "https://example.com/"})),
            None
        );
    }
}
