//! The addresses GOAT sends credentials to and shows as links, per provider. The lists are fixed. A provider whose host is
//! not confirmed has an empty list, so nothing is sent or shown until its driver adds one.

use goat2_contracts::CloudAgentProviderIdKnown as Provider;
use url::{Host, Url};

const MAX_URL: usize = 2048;

/// Why an address was refused. Never repeats the address.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UrlRefusal {
    Invalid,
    NotHttps,
    Credentials,
    Port,
    Host,
    Path,
    /// The host has no public address, or one of its addresses is not public.
    Address,
}

struct Page {
    hosts: &'static [&'static str],
    /// The path before the session id.
    prefix: &'static str,
    id: fn(&str) -> bool,
}

struct Origins {
    page: Option<Page>,
    /// The provider's list of sessions.
    home: Option<&'static str>,
    /// Hosts that get this provider's credentials.
    api: &'static [&'static str],
}

fn word(id: &str, prefix: &str, min: usize, max: usize, extra: &str) -> bool {
    id.strip_prefix(prefix).is_some_and(|rest| {
        (min..=max).contains(&rest.len())
            && rest
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || extra.contains(c))
    })
}

fn devin_id(id: &str) -> bool {
    id.starts_with(|c: char| c.is_ascii_alphanumeric()) && word(id, "", 8, 128, "_-")
}

fn claude_id(id: &str) -> bool {
    ["session_", "cse_", "cshk_"]
        .iter()
        .any(|prefix| word(id, prefix, 8, 128, ""))
}

fn codex_id(id: &str) -> bool {
    word(id, "task_", 8, 128, "_")
}

fn cursor_id(id: &str) -> bool {
    id.strip_prefix("bc-")
        .is_some_and(|rest| rest.starts_with(|c: char| c.is_ascii_alphanumeric()))
        && word(id, "bc-", 8, 128, "-")
}

fn origins(provider: Provider) -> Origins {
    match provider {
        Provider::Devin => Origins {
            page: Some(Page {
                hosts: &["app.devin.ai"],
                prefix: "/sessions/",
                id: devin_id,
            }),
            home: Some("https://app.devin.ai/sessions"),
            api: &["api.devin.ai"],
        },
        Provider::Claude => Origins {
            page: Some(Page {
                hosts: &["claude.ai"],
                prefix: "/code/",
                id: claude_id,
            }),
            home: Some("https://claude.ai/code"),
            api: &["api.anthropic.com"],
        },
        Provider::Codex => Origins {
            page: Some(Page {
                hosts: &["chatgpt.com"],
                prefix: "/codex/tasks/",
                id: codex_id,
            }),
            home: Some("https://chatgpt.com/codex"),
            api: &["chatgpt.com"],
        },
        // Grok's cloud agents run on Cursor's service. Its API reference names these addresses.
        Provider::Grok => Origins {
            page: Some(Page {
                hosts: &["cursor.com"],
                prefix: "/agents/",
                id: cursor_id,
            }),
            home: Some("https://cursor.com/agents"),
            api: &["api.cursor.com"],
        },
        // The Gemini API has no page per session.
        Provider::Antigravity => Origins {
            page: None,
            home: Some("https://antigravity.google.com/"),
            api: &["generativelanguage.googleapis.com"],
        },
        Provider::Cursor => Origins {
            page: Some(Page {
                hosts: &["cursor.com", "www.cursor.com"],
                prefix: "/agents/",
                id: cursor_id,
            }),
            home: Some("https://cursor.com/agents"),
            api: &["api.cursor.com"],
        },
    }
}

/// An https address on one of hosts, without credentials or a port.
fn on_host(raw: &str, hosts: &[&str]) -> Result<Url, UrlRefusal> {
    if raw.len() > MAX_URL
        || raw.contains('\\')
        || raw.chars().any(|c| c.is_control() || c.is_whitespace())
    {
        return Err(UrlRefusal::Invalid);
    }
    let url = Url::parse(raw).map_err(|_| UrlRefusal::Invalid)?;
    // The parser also reads "https:host" and "https:///host". Only the plain form is taken, so what is checked here is
    // what the parser saw.
    let Some(rest) = raw.strip_prefix("https://") else {
        return Err(UrlRefusal::NotHttps);
    };
    let authority = rest.split(['/', '?', '#']).next().unwrap_or_default();
    if authority.contains('@') || !url.username().is_empty() || url.password().is_some() {
        return Err(UrlRefusal::Credentials);
    }
    if !matches!(url.host(), Some(Host::Domain(host)) if hosts.contains(&host)) {
        return Err(UrlRefusal::Host);
    }
    if authority.contains(':') || url.port().is_some() {
        return Err(UrlRefusal::Port);
    }
    if url.host_str() != Some(authority) {
        return Err(UrlRefusal::Host);
    }
    Ok(url)
}

/// An address a driver may send this provider's credentials to.
pub fn api_url(provider: Provider, raw: &str) -> Result<Url, UrlRefusal> {
    on_host(raw, origins(provider).api)
}

/// The page of a session, built from its id. None when the id is not in the provider's format.
pub fn session_page(provider: Provider, session_id: &str) -> Option<String> {
    let page = origins(provider).page?;
    // Devin's own links leave out the prefix of the id.
    let shown = match provider {
        Provider::Devin => session_id.strip_prefix("devin-").unwrap_or(session_id),
        _ => session_id,
    };
    ((page.id)(session_id) && (page.id)(shown))
        .then(|| format!("https://{}{}{shown}", page.hosts[0], page.prefix))
}

/// The provider's own list of sessions, for a session whose id is not known.
pub fn home_page(provider: Provider) -> Option<&'static str> {
    origins(provider).home
}

/// The session id in a page address the provider returned.
pub fn session_id_of(provider: Provider, raw: &str) -> Result<String, UrlRefusal> {
    let page = origins(provider).page.ok_or(UrlRefusal::Host)?;
    let url = on_host(raw, page.hosts)?;
    let id = url.path().strip_prefix(page.prefix).unwrap_or_default();
    if url.query().is_some() || url.fragment().is_some() || !(page.id)(id) {
        return Err(UrlRefusal::Path);
    }
    Ok(id.to_owned())
}

/// A page where a person connects or extends repository access: a GitHub App on github.com, or the provider's own site.
pub fn install_page(provider: Provider, raw: &str) -> Result<String, UrlRefusal> {
    if let Ok(url) = on_host(raw, &["github.com"]) {
        let app = url.path().strip_prefix("/apps/").unwrap_or_default();
        return if app.starts_with(|c: char| c.is_ascii_alphanumeric()) {
            Ok(url.into())
        } else {
            Err(UrlRefusal::Path)
        };
    }
    let hosts = match provider {
        Provider::Grok => &["grok.com"][..],
        _ => origins(provider).page.map_or(&[][..], |page| page.hosts),
    };
    on_host(raw, hosts).map(String::from)
}

/// A pull request on github.com, without query or fragment.
pub fn pull_request_page(raw: &str) -> Result<String, UrlRefusal> {
    let url = on_host(raw, &["github.com"])?;
    let parts: Vec<&str> = url.path().trim_matches('/').split('/').collect();
    match parts[..] {
        [owner, repo, "pull", number]
            if !owner.is_empty()
                && !repo.is_empty()
                && !number.is_empty()
                && number.bytes().all(|b| b.is_ascii_digit()) =>
        {
            Ok(format!("https://github.com/{owner}/{repo}/pull/{number}"))
        }
        _ => Err(UrlRefusal::Path),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn credentials_go_only_to_the_providers_own_https_host() {
        assert!(api_url(Provider::Devin, "https://api.devin.ai/v1/x?y=1").is_ok());
        let refused = [
            ("http://api.devin.ai/v1", UrlRefusal::NotHttps),
            ("https://me:pw@api.devin.ai/v1", UrlRefusal::Credentials),
            ("https://@api.devin.ai/v1", UrlRefusal::Credentials),
            ("https://api.devin.ai:8443/v1", UrlRefusal::Port),
            ("https://api.devin.ai:443/v1", UrlRefusal::Port),
            ("https://api.devin.ai.evil.test/v1", UrlRefusal::Host),
            ("https://evil.test/api.devin.ai", UrlRefusal::Host),
            ("https://api.devin.ai./v1", UrlRefusal::Host),
            ("https:api.devin.ai:8443/v1", UrlRefusal::NotHttps),
            ("https:/api.devin.ai/v1", UrlRefusal::NotHttps),
            ("https:///api.devin.ai/v1", UrlRefusal::Host),
            ("https://127.0.0.1/v1", UrlRefusal::Host),
            ("https://[::ffff:127.0.0.1]/v1", UrlRefusal::Host),
            ("https://api.anthropic.com/v1", UrlRefusal::Host),
            ("https:\\\\api.devin.ai/v1", UrlRefusal::Invalid),
            ("https://api.devin.ai/a b", UrlRefusal::Invalid),
            ("not an address", UrlRefusal::Invalid),
        ];
        for (raw, why) in refused {
            assert_eq!(api_url(Provider::Devin, raw), Err(why), "{raw}");
        }
        assert!(api_url(Provider::Grok, "https://api.cursor.com/v1/agents").is_ok());
        for other in [
            "https://api.x.ai/v1",
            "https://cursor.com/v1",
            "https://grok.com/v1",
        ] {
            assert_eq!(api_url(Provider::Grok, other), Err(UrlRefusal::Host));
        }
    }

    #[test]
    fn session_pages_are_built_from_checked_ids() {
        let pages = [
            (
                Provider::Devin,
                "abc123def456",
                "https://app.devin.ai/sessions/abc123def456",
            ),
            (
                Provider::Claude,
                "cse_ABCdef12345",
                "https://claude.ai/code/cse_ABCdef12345",
            ),
            (
                Provider::Claude,
                "cshk_ABCdef12345",
                "https://claude.ai/code/cshk_ABCdef12345",
            ),
            (
                Provider::Claude,
                "session_ABCdef123",
                "https://claude.ai/code/session_ABCdef123",
            ),
            (
                Provider::Codex,
                "task_e_68ab12cd34ef",
                "https://chatgpt.com/codex/tasks/task_e_68ab12cd34ef",
            ),
            (
                Provider::Grok,
                "bc-1a2b3c4d-5e6f",
                "https://cursor.com/agents/bc-1a2b3c4d-5e6f",
            ),
            (
                Provider::Cursor,
                "bc-1a2b3c4d-5e6f",
                "https://cursor.com/agents/bc-1a2b3c4d-5e6f",
            ),
        ];
        for (provider, id, page) in pages {
            assert_eq!(session_page(provider, id).as_deref(), Some(page));
            assert_eq!(session_id_of(provider, page).as_deref(), Ok(id));
        }
        for bad in [
            "../../settings",
            "cse_",
            "cse_abc/def12345",
            "session_abc?x=12345",
            "bc-12345678",
        ] {
            assert_eq!(session_page(Provider::Claude, bad), None, "{bad}");
        }
        let devin = session_page(Provider::Devin, "devin-abc123def456");
        let page = "https://app.devin.ai/sessions/abc123def456";
        assert_eq!(devin.as_deref(), Some(page));
        assert_eq!(session_page(Provider::Devin, "devin-abc"), None);
        assert_eq!(session_page(Provider::Grok, "agent-12345678"), None);
        assert_eq!(session_page(Provider::Antigravity, "abc123def456"), None);
        let query = "https://claude.ai/code/cse_ABCdef12345?next=https://evil.test";
        assert_eq!(
            session_id_of(Provider::Claude, query),
            Err(UrlRefusal::Path)
        );
        // Only Grok and Cursor have their pages there, and no other site is Grok's.
        let page = "https://cursor.com/agents/bc-1a2b3c4d-5e6f";
        for provider in [Provider::Devin, Provider::Claude, Provider::Codex] {
            assert_eq!(session_id_of(provider, page), Err(UrlRefusal::Host));
        }
        for other in [
            "https://grok.com/agents/bc-1a2b3c4d-5e6f",
            "https://www.cursor.com/agents/bc-1a2b3c4d-5e6f",
        ] {
            assert_eq!(session_id_of(Provider::Grok, other), Err(UrlRefusal::Host));
        }
    }

    #[test]
    fn links_a_person_opens_are_github_apps_pull_requests_or_the_provider() {
        let app = "https://github.com/apps/claude/installations/new";
        assert_eq!(install_page(Provider::Claude, app).as_deref(), Ok(app));
        assert!(install_page(Provider::Devin, "https://app.devin.ai/settings").is_ok());
        let integrations = "https://grok.com/dashboard/integrations";
        assert!(install_page(Provider::Grok, integrations).is_ok());
        assert!(install_page(Provider::Cursor, integrations).is_err());
        for bad in [
            "https://github.com/login",
            "https://github.com/apps/",
            "https://github.com.evil.test/apps/claude",
            "https://app.devin.ai/settings",
            "javascript:alert(1)",
        ] {
            assert!(install_page(Provider::Claude, bad).is_err(), "{bad}");
        }
        assert_eq!(
            pull_request_page("https://github.com/a/b/pull/7?x=1#y").as_deref(),
            Ok("https://github.com/a/b/pull/7")
        );
        assert!(pull_request_page("https://github.com/a/b/pull/7x").is_err());
        assert!(pull_request_page("https://gitlab.com/a/b/pull/7").is_err());
    }
}
