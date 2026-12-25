//! Whether a multi-provider engine (OpenCode, Pi) can reach the Gemini API with a key.
//!
//! A person can give a provider any id, so only its API type, its URL and its model ids are read.

/// One model as an engine's inventory lists it.
#[derive(Debug, Clone, Copy)]
pub struct ListedModel<'a> {
    pub model: &'a str,
    /// The API type or SDK package, for example google-generative-ai or @ai-sdk/google.
    pub api: Option<&'a str>,
    pub url: Option<&'a str>,
}

/// Services that serve Gemini models under their own account.
const OWN_ACCOUNT_HOSTS: [&str; 4] = [
    "openrouter.ai",
    "opencode.ai",
    "ai-gateway.vercel.sh",
    "githubcopilot.com",
];

/// Some(true) when a listed model uses a Google API, Some(false) when a complete list has none, and
/// None when that cannot be told: an empty list, a model without its API type, or a Gemini model
/// behind an address this host does not know.
pub fn uses_gemini_api<'a>(models: impl IntoIterator<Item = ListedModel<'a>>) -> Option<bool> {
    let mut any = false;
    let mut unclear = false;
    for listed in models {
        any = true;
        let api = listed.api.map(str::trim).unwrap_or("").to_ascii_lowercase();
        let host = listed.url.and_then(host_of);
        if api.contains("google")
            || api.contains("gemini")
            || host
                .as_deref()
                .is_some_and(|h| in_domain(h, "googleapis.com"))
        {
            return Some(true);
        }
        let own_account = host
            .as_deref()
            .is_some_and(|h| OWN_ACCOUNT_HOSTS.iter().any(|known| in_domain(h, known)));
        if api.is_empty() || (listed.model.to_ascii_lowercase().contains("gemini") && !own_account)
        {
            unclear = true;
        }
    }
    (any && !unclear).then_some(false)
}

/// Whether the Google models of a list all come from the built-in provider named google at Google's
/// own address. Such a model uses the key the engine stores for it, or one from the environment.
pub fn uses_builtin_google_only<'a>(
    models: impl IntoIterator<Item = (&'a str, ListedModel<'a>)>,
) -> bool {
    let mut google = false;
    for (provider, listed) in models {
        if uses_gemini_api([listed]) == Some(false) {
            continue;
        }
        let api = listed.api.map(str::trim).unwrap_or_default();
        let own_address = listed.url.is_none_or(|url| {
            url.trim().is_empty()
                || host_of(url).as_deref() == Some("generativelanguage.googleapis.com")
        });
        if provider != "google"
            || !matches!(api, "google-generative-ai" | "@ai-sdk/google")
            || !own_address
        {
            return false;
        }
        google = true;
    }
    google
}

fn in_domain(host: &str, domain: &str) -> bool {
    host == domain
        || host
            .strip_suffix(domain)
            .is_some_and(|rest| rest.ends_with('.'))
}

fn host_of(url: &str) -> Option<String> {
    let rest = url.trim().split_once("://")?.1;
    let authority = rest.split(['/', '?', '#', '\\']).next()?;
    let host = authority.rsplit('@').next()?;
    let host = host.split(':').next()?.trim_end_matches('.');
    (!host.is_empty()).then(|| host.to_ascii_lowercase())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn listed<'a>(model: &'a str, api: Option<&'a str>, url: Option<&'a str>) -> ListedModel<'a> {
        ListedModel { model, api, url }
    }

    #[test]
    fn only_the_builtin_google_provider_uses_the_stored_key() {
        const URL: &str = "https://generativelanguage.googleapis.com/v1beta";
        let google = ("google", listed("g", Some("@ai-sdk/google"), None));
        let pi = (
            "google",
            listed("g", Some("google-generative-ai"), Some(URL)),
        );
        let other = ("openai", listed("o", Some("@ai-sdk/openai"), None));
        assert!(uses_builtin_google_only([google, other]));
        assert!(uses_builtin_google_only([pi]));
        for (provider, model) in [
            ("work", listed("g", Some("@ai-sdk/google"), None)),
            ("google", listed("g", Some("@ai-sdk/google-vertex"), None)),
            (
                "google",
                listed("g", Some("@ai-sdk/google"), Some("https://proxy.test")),
            ),
            (
                "proxy",
                listed("gemini-4", Some("openai"), Some("https://proxy.test")),
            ),
            ("unknown", listed("m", None, None)),
        ] {
            assert!(
                !uses_builtin_google_only([google, (provider, model)]),
                "{provider}"
            );
        }
        assert!(!uses_builtin_google_only([other]));
    }

    #[test]
    fn a_google_api_is_found_whatever_the_provider_is_called() {
        for (api, url) in [
            (Some("google-generative-ai"), None),
            (Some("@ai-sdk/google"), None),
            (Some("@ai-sdk/google-vertex"), None),
            (
                Some("openai-completions"),
                Some("https://generativelanguage.googleapis.com/v1beta/openai"),
            ),
        ] {
            let models = [
                listed("claude", Some("anthropic-messages"), None),
                listed("my-model", api, url),
            ];
            assert_eq!(uses_gemini_api(models), Some(true), "{api:?} {url:?}");
        }
    }

    #[test]
    fn a_complete_list_without_google_is_clear() {
        let models = [
            listed(
                "claude",
                Some("anthropic-messages"),
                Some("https://api.anthropic.com"),
            ),
            listed(
                "google/gemini-4-pro",
                Some("openai-completions"),
                Some("https://openrouter.ai/api/v1"),
            ),
        ];
        assert_eq!(uses_gemini_api(models), Some(false));
    }

    #[test]
    fn an_incomplete_list_or_an_unknown_proxy_stays_unknown() {
        assert_eq!(uses_gemini_api([]), None);
        assert_eq!(uses_gemini_api([listed("x", None, None)]), None);
        for url in [
            None,
            Some("http://127.0.0.1:8080/v1"),
            Some("https://openrouter.ai.evil.example/v1"),
            Some("https://openrouter.ai@evil.example/v1"),
        ] {
            assert_eq!(
                uses_gemini_api([listed("gemini-4-flash", Some("openai-completions"), url)]),
                None,
                "{url:?}"
            );
        }
    }
}
