//! Account status, plan labels and the base-URL route that decides which usage reads apply.

use super::*;

/// Whether `OPENAI_API_KEY` is non-empty in the launch environment (overrides stored credentials,
/// so `account/logout` cannot clear it).
pub(super) fn has_env_openai_api_key(options: &CodexEngineOptions) -> bool {
    if let Some((_, val)) = options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "OPENAI_API_KEY")
    {
        return !val.to_string_lossy().trim().is_empty();
    }
    std::env::var("OPENAI_API_KEY")
        .ok()
        .is_some_and(|v| !v.trim().is_empty())
}

/// v1 `accountProbeStatus` (CodexProviderAccount.ts:133-170).
pub(super) fn account_status(
    account: &AccountResponse,
    effective_base_url: Option<&str>,
    login_hint: LoginHint,
    env_api_key: bool,
) -> (ServerProviderState, ServerProviderAuth, Option<String>) {
    if account.account.is_none()
        && account.requires_openai_auth
        && !routes_away_from_openai(effective_base_url)
    {
        let message = match login_hint {
            LoginHint::Instance => "Codex CLI is not authenticated for this provider instance. Sign in to this instance and try again.".into(),
            LoginHint::Home(None) => "Codex CLI is not authenticated. Run `codex login` and try again.".into(),
            LoginHint::Home(Some(home)) => format!(
                "Codex CLI is not authenticated. Run `codex login` with CODEX_HOME set to {} and try again.",
                serde_json::to_string(&home).unwrap_or(home)
            ),
        };
        let mut unauthenticated = auth(ServerProviderAuthStatus::Unauthenticated);
        unauthenticated.can_logout = Some(false);
        return (ServerProviderState::Error, unauthenticated, Some(message));
    }
    let mut auth = auth(if account.account.is_some() {
        ServerProviderAuthStatus::Authenticated
    } else {
        ServerProviderAuthStatus::Unknown
    });
    if let Some(a) = &account.account {
        let kind = a
            .get("type")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|k| !k.is_empty());
        auth.auth_type = kind.map(str::to_string);
        auth.source = match kind {
            Some("apiKey") => Some(goat2_contracts::ProviderAuthSource::ByokApiKey),
            Some("amazonBedrock") | Some("gcp") => {
                Some(goat2_contracts::ProviderAuthSource::CloudIam)
            }
            Some("chatgpt") => Some(goat2_contracts::ProviderAuthSource::SubscriptionOauth),
            _ => None,
        };
        auth.plan_tier = a
            .get("planType")
            .and_then(Value::as_str)
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_owned);
        auth.label = match kind {
            Some("apiKey") => Some("OpenAI API Key".into()),
            Some("amazonBedrock") => Some("Amazon Bedrock".into()),
            Some("gcp") => Some("Google Cloud Vertex AI".into()),
            Some("chatgpt") => {
                plan_label(a.get("planType").and_then(Value::as_str)).map(str::to_string)
            }
            _ => None,
        };
        if kind == Some("chatgpt") {
            // v1 `...(authEmail ? { email } : {})` (CodexProviderAccount.ts:145-153): an empty one is omitted.
            auth.email = a
                .get("email")
                .and_then(Value::as_str)
                .map(str::trim)
                .filter(|e| !e.is_empty())
                .map(str::to_string);
        }
        auth.can_logout = Some(match kind {
            Some("chatgpt") => true,
            Some("apiKey") => !env_api_key,
            _ => false,
        });
    } else {
        auth.can_logout = Some(false);
    }
    (ServerProviderState::Ready, auth, None)
}

pub(super) fn auth(status: ServerProviderAuthStatus) -> ServerProviderAuth {
    ServerProviderAuth::with_status(status)
}

/// v1 `codexPlanLabel`.
pub(super) fn plan_label(plan: Option<&str>) -> Option<&'static str> {
    Some(match plan? {
        "free" => "ChatGPT Free Subscription",
        "go" => "ChatGPT Go Subscription",
        "plus" => "ChatGPT Plus Subscription",
        "pro" => "ChatGPT Pro 200 Subscription",
        "prolite" => "ChatGPT Pro 100 Subscription",
        "promax" => "ChatGPT Pro 500 Subscription",
        "self_serve_business_prolite" => "ChatGPT Business Premium Subscription",
        "team" | "self_serve_business_usage_based" | "business" => "ChatGPT Business Subscription",
        "ent26"
        | "hc_consumption"
        | "law"
        | "finserv"
        | "enterprise_cbp_automation"
        | "enterprise_cbp_usage_based"
        | "enterprise" => "ChatGPT Enterprise Subscription",
        "edu" | "edu_plus" | "edu_pro" => "ChatGPT Edu Subscription",
        "sci" => "ChatGPT Science Subscription",
        "sci_plus" => "ChatGPT Science Plus Subscription",
        "unknown" => "ChatGPT Subscription",
        _ => return None,
    })
}

/// CODEX_HOME the factory sets for Codex, for the sign-in hint.
pub(super) fn codex_home_setting(options: &CodexEngineOptions) -> Option<String> {
    options
        .env_set
        .iter()
        .rev()
        .find(|(k, _)| k == "CODEX_HOME")
        .map(|(_, v)| v.to_string_lossy().into_owned())
}

/// WHATWG URL parsing (the `url` crate, as v1's `new URL`: percent-decoding, IPv4 forms, IPv6,
/// UTS46/IDNA). `None` where `new URL` throws.
pub(super) fn parse_url(text: &str) -> Option<url::Url> {
    url::Url::parse(text).ok()
}

/// v1 `url.hostname` (IPv6 keeps its brackets; IDNA hosts are punycode).
pub(super) fn hostname(url: &url::Url) -> &str {
    url.host_str().unwrap_or("")
}

/// v1 `url.origin`.
pub(super) fn origin(url: &url::Url) -> String {
    url.origin().ascii_serialization()
}

/// v1 `/^https?:$/.test(url.protocol)`.
pub(super) fn is_http(url: &url::Url) -> bool {
    matches!(url.scheme(), "http" | "https")
}

/// v1 `readEffectiveBaseUrl` (OpenCodexRoute.ts:151-178): configuration wins only where the
/// selected provider's endpoint is actually observable.
pub(super) fn read_effective_base_url(
    config: &Value,
    env_openai_base_url: Option<&str>,
) -> Option<String> {
    let root = config.as_object()?;
    let provider = match root.get("model_provider") {
        None | Some(Value::Null) => Value::from("openai"),
        Some(v) => v.clone(),
    };
    let selected = provider
        .as_str()
        .and_then(|p| root.get("model_providers")?.get(p))
        .filter(|v| v.is_object());
    let non_null = |v: Option<&Value>| v.filter(|v| !v.is_null()).cloned();
    let configured = non_null(root.get("openai_base_url"))
        .or_else(|| non_null(selected.and_then(|s| s.get("base_url"))));
    let is_openai = provider.as_str() == Some("openai");
    if is_openai
        && let Some(env) = env_openai_base_url
        && configured.as_ref().and_then(Value::as_str) != Some(env)
    {
        return None;
    }
    let base = if is_openai {
        configured.unwrap_or_else(|| Value::from("https://api.openai.com/v1"))
    } else {
        non_null(selected.and_then(|s| s.get("base_url")))?
    };
    let url = parse_url(base.as_str()?)?;
    // `url.username || url.password || url.search || url.hash`: an empty "?" or "#" is "" in JS.
    if !url.username().is_empty()
        || url.password().is_some_and(|p| !p.is_empty())
        || url.query().is_some_and(|q| !q.is_empty())
        || url.fragment().is_some_and(|f| !f.is_empty())
    {
        return None;
    }
    Some(url.as_str().trim_end_matches('/').to_string())
}

/// v1 `routesAwayFromOpenAi`.
pub(super) fn routes_away_from_openai(effective_base_url: Option<&str>) -> bool {
    let Some(url) = effective_base_url.and_then(parse_url) else {
        return false;
    };
    let host = hostname(&url).trim_end_matches('.');
    !host.is_empty()
        && !["openai.com", "chatgpt.com"]
            .iter()
            .any(|d| host == *d || host.ends_with(&format!(".{d}")))
}

/// v1 `codexRouteBaseUrl`: `Some(None)` is Codex's auth-dependent OpenAI default; `None` a
/// route that cannot be read.
pub(super) fn route_base_url(config: &Value) -> Option<Option<String>> {
    let root = config.as_object()?;
    let text = |v: Option<&Value>| -> Option<Option<String>> {
        match v {
            None | Some(Value::Null) => Some(None),
            Some(Value::String(s)) => Some(Some(s.clone())),
            Some(_) => None,
        }
    };
    let provider = match root.get("model_provider") {
        None | Some(Value::Null) => "openai".to_string(),
        Some(Value::String(s)) => s.clone(),
        Some(_) => return None,
    };
    if provider == "openai" {
        return Some(text(root.get("openai_base_url"))?.filter(|s| !s.is_empty()));
    }
    let entry = root.get("model_providers")?.get(&provider)?;
    text(entry.get("base_url"))
}

/// v1 `routesToNativeOpenai`.
pub(super) fn routes_to_native_openai(config: &Value) -> bool {
    match route_base_url(config) {
        None => false,
        Some(None) => true,
        Some(Some(base)) => parse_url(&base).is_some_and(|u| {
            u.scheme() == "https" && matches!(hostname(&u), "api.openai.com" | "chatgpt.com")
        }),
    }
}

/// v1 `codexCustomEndpoint`: the origin of a custom endpoint Codex sends model requests to.
pub(super) fn custom_endpoint(config: &Value) -> Option<String> {
    let base = route_base_url(config)??;
    let url = parse_url(&base)?;
    (is_http(&url) && !routes_to_native_openai(config)).then(|| origin(&url))
}

/// v1 `codexEndpoint`: the configured endpoint, else the effective route's when it leaves OpenAI.
pub(super) fn codex_endpoint(
    config: Option<&Value>,
    effective_base_url: Option<&str>,
) -> Option<String> {
    let custom = config.and_then(custom_endpoint);
    if custom.is_some() || !routes_away_from_openai(effective_base_url) {
        return custom;
    }
    parse_url(effective_base_url?)
        .filter(is_http)
        .map(|u| origin(&u))
}

/// Where a session's model requests go, as far as the Codex sign-in's own limits are concerned.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum UsageRoute {
    /// Codex's own OpenAI or ChatGPT service: the sign-in's limits gate the session.
    Native,
    /// Another endpoint (OpenCodex, a gateway, a local model): the sign-in's limits do not gate
    /// the session. Holds what to name it: an origin (never a path, query or credentials), else
    /// a generic name.
    Routed(String),
}

/// The route of a session from its `config/read` answer for the session's cwd and the
/// `OPENAI_BASE_URL` its Codex process sees; None when the answer is unreadable. The probe's
/// rule (usage_from_snapshot, v1 `codexRoutesSpendNativeQuota`): only a config that routes to
/// native OpenAI keeps the sign-in's limits. `OPENAI_BASE_URL` counts only where the config
/// leaves Codex's built-in provider on its default endpoint, the one place it can apply, and
/// keeps them only when it names native OpenAI the same way (`routes_to_native_openai`).
pub(crate) fn session_usage_route(
    answer: Value,
    env_openai_base_url: Option<&str>,
) -> Option<UsageRoute> {
    let config = read_config(answer)?;
    if !routes_to_native_openai(&config) {
        let named = custom_endpoint(&config).unwrap_or_else(|| "a custom model provider".into());
        return Some(UsageRoute::Routed(named));
    }
    if route_base_url(&config) == Some(None)
        && let Some(env) = env_openai_base_url.filter(|e| !e.trim().is_empty())
        && !parse_url(env).is_some_and(|u| {
            u.scheme() == "https" && matches!(hostname(&u), "api.openai.com" | "chatgpt.com")
        })
    {
        let named = parse_url(env)
            .filter(is_http)
            .map(|u| origin(&u))
            .unwrap_or_else(|| "a custom OpenAI endpoint".into());
        return Some(UsageRoute::Routed(named));
    }
    Some(UsageRoute::Native)
}
