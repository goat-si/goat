//! Safe failure classification from apps/engine-helper/src/failures.ts.
use regex::Regex;
use std::sync::OnceLock;

/// apps/engine-helper/src/failures.ts:10: recognized failure categories.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum FailureCategory {
    Auth,
    UsageLimit,
    Billing,
    ModelNotFound,
}
/// apps/engine-helper/src/failures.ts:53: fields used only for classification.
#[derive(Default)]
pub(crate) struct FailureSignal<'a> {
    pub status: Option<u16>,
    pub name: Option<&'a str>,
    pub kind: Option<&'a str>,
    pub text: Option<&'a str>,
}
/// The four classifiers; a pattern that does not compile (never, they are fixed) matches nothing.
fn patterns() -> &'static [Option<Regex>; 4] {
    static PATTERNS: OnceLock<[Option<Regex>; 4]> = OnceLock::new();
    PATTERNS.get_or_init(|| {
        let p = [
            r"unauthori[sz]ed|unauthenticated|authenticat\w{0,6}:? +(?:required|failed)|not (?:signed|logged) in|(?:sign|log)[- ]?in (?:required|again)|invalid api key|incorrect api key|(?:api key|token|credentials?) (?:(?:has|have) )?(?:expired|been revoked)|expired (?:api key|token|credentials?)",
            r"(?:usage|request|monthly|team|account|plan) quota (?:exceeded|reached)|(?:account|team|plan|monthly|daily) usage limit|usage limit (?:for|on) (?:your|this) (?:account|team|plan)|plan limit|out of (?:usage|requests)|rate limit(?:ed| exceeded| reached)?",
            r"(?:no|insufficient|not enough|out of)(?: usage)? credits?|credit balance|spend(?:ing)? limit|billing (?:issue|problem|required|error)|payment (?:required|failed|method)|upgrade (?:your|to a) plan",
            r"model(?: \S{1,120})? (?:not found|does not exist|is not available|not supported)|(?:unknown|no such) model|model not found",
        ];
        p.map(|p| Regex::new(&format!(r"(?i)(?:^|[\s,;:!?(])(?:{p})(?:$|[\s,;:!?)]|\.(?:\s|$))")).ok())
    })
}
fn matches(pattern: &Option<Regex>, text: &str) -> bool {
    pattern.as_ref().is_some_and(|re| re.is_match(text))
}

/// apps/engine-helper/src/failures.ts:53: classify bounded text without returning it.
pub(crate) fn failure_category(signal: &FailureSignal<'_>) -> Option<FailureCategory> {
    let text: String = String::from_utf16_lossy(
        &signal
            .text
            .unwrap_or("")
            .encode_utf16()
            .take(2000)
            .collect::<Vec<_>>(),
    );
    let p = patterns();
    if matches!(signal.status, Some(401 | 403))
        || matches!(
            signal.name,
            Some("ProviderAuthError" | "AuthenticationError")
        )
        || signal.kind == Some("provider.auth")
        || matches(&p[0], &text)
    {
        return Some(FailureCategory::Auth);
    }
    if signal.status == Some(402) || matches(&p[2], &text) {
        return Some(FailureCategory::Billing);
    }
    let claude = text
        .strip_prefix("You've hit your ")
        .and_then(|rest| rest.split(['\n', '·']).next())
        .is_some_and(|s| Regex::new(r"\blimit\b").is_ok_and(|re| re.is_match(s)));
    if signal.status == Some(429)
        || signal.name == Some("RateLimitError")
        || matches!(signal.kind, Some("provider.quota" | "provider.rate-limit"))
        || claude
        || matches(&p[1], &text)
    {
        return Some(FailureCategory::UsageLimit);
    }
    if matches(&p[3], &text) {
        return Some(FailureCategory::ModelNotFound);
    }
    None
}
/// apps/engine-helper/src/failures.ts:67: fixed user-facing failure text.
pub(crate) fn safe_failure(
    engine: &str,
    category: FailureCategory,
) -> (String, &'static str, bool) {
    match category {
        FailureCategory::Auth => (
            format!("{engine} sign-in required: the provider rejected the credentials."),
            "provider_error",
            true,
        ),
        FailureCategory::UsageLimit => (
            format!("{engine} usage limit reached."),
            "usage_limit",
            false,
        ),
        FailureCategory::Billing => (
            format!("{engine} stopped: the provider account needs billing or credits."),
            "provider_error",
            false,
        ),
        FailureCategory::ModelNotFound => (
            format!("{engine} stopped: the selected model was not found."),
            "provider_error",
            false,
        ),
    }
}
