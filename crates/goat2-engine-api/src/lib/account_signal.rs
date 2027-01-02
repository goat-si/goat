//! What a provider error says about the account behind it, reduced to facts that carry no provider text
//! (docs/design/devlog/2026-12-22-multi-account-detection-core.md). A driver reads its own errors with
//! [AccountSignal::from_error] and sends [crate::EngineEvent::AccountSignal]; the host decides what the
//! facts mean for the driver (goat2-host-engines providers/account_health.rs).

use serde_json::Value;

/// Most bytes of error text read for markers.
const MAX_SCAN_BYTES: usize = 16 * 1024;
const MAX_JSON_NODES: usize = 128;
const MAX_JSON_DEPTH: usize = 8;
/// Longest wait taken from a provider error: 30 days.
pub const MAX_STATED_WAIT_MS: i64 = 30 * 24 * 60 * 60 * 1000;

/// The account conditions this build recognizes in provider errors. The first match in this order wins.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum AccountErrorCode {
    /// Grok's billing endpoint refuses accounts in privacy mode. Says nothing about the sign-in.
    PrivacyMode,
    OrgDisabled,
    /// A 403 that names a terms of service violation.
    TosViolation,
    AccountDeactivated,
    /// The subscription expired or is not active.
    SubscriptionInactive,
    /// The plan or the account's permission no longer covers this use; signing in again refreshes it.
    PlanChanged,
    /// The sign-in was revoked or can not be renewed.
    CredentialsRevoked,
    /// The provider wants the person to verify the account.
    ValidationRequired,
    AccessRefused,
    /// "Please sign in to view account usage": a usage page's text, not proof of a sign-out.
    UsageViewSignIn,
    SpendLimit,
    CreditsDepleted,
    BillingRequired,
    SubscriptionSharing,
    UsageLimit,
    RateLimit,
}

use AccountErrorCode as C;

/// Lowercase markers, matched between characters that cannot continue a code word.
const MARKERS: &[(C, &[&str])] = &[
    (C::PrivacyMode, &["wke=privacy-mode"]),
    (
        C::OrgDisabled,
        &[
            "oauth_organization_disabled",
            "organization_disabled",
            "organization has been disabled",
        ],
    ),
    (C::TosViolation, &["tos_violation"]),
    (
        C::AccountDeactivated,
        &[
            "account_deactivated",
            "deactivated_workspace",
            "workspace_deactivated",
            "account has been deactivated",
        ],
    ),
    (
        C::SubscriptionInactive,
        &["subscription_expired", "subscription_inactive"],
    ),
    (
        C::PlanChanged,
        &["plan_downgraded", "account_permission_denied"],
    ),
    (
        C::CredentialsRevoked,
        &[
            "invalid_grant",
            "refresh_token_invalidated",
            "refresh_token_reused",
            "refresh_token_expired",
            "token_invalidated",
            "token_revoked",
        ],
    ),
    (
        C::ValidationRequired,
        &["validation_required", "verify your account"],
    ),
    (
        C::AccessRefused,
        &["access_refused", "the provider rejected the credentials"],
    ),
    (C::UsageViewSignIn, &["sign in to view account usage"]),
    (
        C::SpendLimit,
        &[
            "apikeyspendlimitexceeded",
            "projectspendlimitexceeded",
            "organizationspendlimitexceeded",
            "gatewayspendlimitexceeded",
            "workspace_owner_usage_limit_reached",
            "workspace_member_usage_limit_reached",
            "enforced_spend_limit_reached",
            "enforced spend limit reached",
            "enforcedspendlimitreached",
        ],
    ),
    (
        C::CreditsDepleted,
        &[
            "workspace_owner_credits_depleted",
            "workspace_member_credits_depleted",
        ],
    ),
    (
        C::BillingRequired,
        &[
            "billing_error",
            "credit balance is too low",
            "insufficient_quota",
            "needs billing or credits",
        ],
    ),
    (
        C::UsageLimit,
        &[
            "usagelimitexceeded",
            "usage_limit_exceeded",
            "usage_limit_reached",
            "usagelimiterror",
            "usage limit reached",
            "usage limit exceeded",
            "resource_exhausted",
            "quota_exhausted",
            "quota_exceeded",
            "quota exhausted",
            "quota exceeded",
            "quota reached",
        ],
    ),
    (
        C::RateLimit,
        &[
            "ratelimitexceeded",
            "ratelimiterror",
            "rate_limit_error",
            "rate_limit_exceeded",
            "rate_limit_reached",
            "rate_limit",
            "rate limit exceeded",
            "rate limit reached",
            "too many requests",
        ],
    ),
];

/// Facts about the account behind one provider error.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct AccountSignal {
    pub http_status: Option<u16>,
    pub code: Option<AccountErrorCode>,
    /// The provider's own name of the limit, when it names one ("five_hour", "seven_day_opus").
    pub bucket: Option<String>,
    /// When the limit ends (ms since the epoch).
    pub reset_at_ms: Option<i64>,
    /// The provider's https address for an appeal; only with [AccountErrorCode::TosViolation].
    pub appeal_url: Option<String>,
}

impl AccountSignal {
    /// A limit the driver already recognized, with the reset it resolved.
    pub fn usage_limit(reset_at: Option<&str>) -> Self {
        Self::of(C::UsageLimit).with_reset_at(reset_at)
    }

    pub fn of(code: AccountErrorCode) -> Self {
        Self {
            code: Some(code),
            ..Self::default()
        }
    }

    /// Reads a provider error. None when it says nothing about the account. No text is kept. A refusal (HTTP
    /// 401, 402 or 403) counts only from http_status or a field of data: error text can quote a tool's or a
    /// web page's own refusal.
    pub fn from_error(
        http_status: Option<u16>,
        texts: &[&str],
        data: Option<&Value>,
        now_ms: i64,
    ) -> Option<Self> {
        Self::read(http_status, texts, data, now_ms, false)
    }

    /// [Self::from_error] for a provider that states its refusals only in the error text. The host must not
    /// close an account for long on one of them.
    pub fn from_error_text(
        http_status: Option<u16>,
        texts: &[&str],
        data: Option<&Value>,
        now_ms: i64,
    ) -> Option<Self> {
        Self::read(http_status, texts, data, now_ms, true)
    }

    fn read(
        http_status: Option<u16>,
        texts: &[&str],
        data: Option<&Value>,
        now_ms: i64,
        refusals_in_text: bool,
    ) -> Option<Self> {
        let mut all = String::new();
        for text in texts {
            push_bounded(&mut all, text);
        }
        let mut facts = JsonFacts::default();
        if let Some(data) = data {
            let mut budget = MAX_JSON_NODES;
            facts.walk(data, 0, &mut budget, &mut all, now_ms);
        }
        let lower = all.to_ascii_lowercase();
        let wait = facts
            .retry_delay_ms
            .or(facts.quota_reset_delay_ms)
            .or_else(|| stated_wait_ms(&lower));
        let (abs_reset_ms, dedicated_limit_reset) = match facts.reset_at_ms {
            Some(pair) => (Some(pair.0), pair.1),
            None => match stated_reset_at_ms(&all, &lower, now_ms) {
                Some((ms, dedicated)) => (Some(ms), dedicated),
                None => (None, false),
            },
        };
        let reset_at_ms = wait
            .map(|ms| now_ms.saturating_add(ms.min(MAX_STATED_WAIT_MS)))
            .or(abs_reset_ms);
        let has_limit_evidence = dedicated_limit_reset || has_usage_limit_evidence(&lower);
        let status = http_status.or(facts.status).or_else(|| {
            if refusals_in_text {
                stated_http_status(&lower)
            } else {
                [429u16, 529]
                    .into_iter()
                    .find(|&s| has_stated_status_lower(&lower, s))
            }
            .or_else(|| {
                (abs_reset_ms.is_some()
                    && has_limit_evidence
                    && has_stated_status_lower(&lower, 400))
                .then_some(400)
            })
        });
        let refused = matches!(status, Some(401 | 403)) || word(&lower, "permission_denied");
        let mut code = MARKERS
            .iter()
            .find(|(code, needles)| {
                (*code != C::TosViolation || refused) && needles.iter().any(|n| word(&lower, n))
            })
            .map(|(code, _)| *code);
        if code.is_none_or(|c| c as u8 > C::CredentialsRevoked as u8)
            && matches!(status, Some(401 | 403))
            && (word(&lower, "revoked") || word(&lower, "user:profile"))
        {
            code = Some(C::CredentialsRevoked);
        }
        if code.is_none_or(|c| c as u8 > C::SubscriptionSharing as u8)
            && lower.contains("subscription_sharing_")
        {
            code = Some(C::SubscriptionSharing);
        }
        // Promote HTTP 400 responses to RateLimit only when an absolute future reset timestamp is
        // paired with usage/rate-limit evidence (or a dedicated usage-limit reset field), never on
        // generic validation errors or relative waits, and never demoting billing/auth codes.
        if status == Some(400)
            && abs_reset_ms.is_some()
            && (code == Some(C::UsageLimit) || (code.is_none() && has_limit_evidence))
        {
            code = Some(C::RateLimit);
        }
        if code.is_none() && !matches!(status, Some(401 | 402 | 403 | 429 | 529)) {
            return None;
        }
        Some(Self {
            http_status: status,
            code,
            bucket: None,
            reset_at_ms,
            appeal_url: (code == Some(C::TosViolation))
                .then(|| appeal_url(&all))
                .flatten(),
        })
    }

    /// Adds a reset the driver resolved, unless the error stated its own wait.
    pub fn with_reset_at(mut self, reset_at: Option<&str>) -> Self {
        if self.reset_at_ms.is_none() {
            self.reset_at_ms = reset_at.and_then(crate::parse_rfc3339_ms);
        }
        self
    }

    pub fn with_bucket(mut self, bucket: Option<&str>) -> Self {
        self.bucket = bucket
            .filter(|b| {
                !b.is_empty()
                    && b.len() <= 64
                    && b.bytes()
                        .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_')
            })
            .map(str::to_owned);
        self
    }
}

fn push_bounded(all: &mut String, text: &str) {
    let room = MAX_SCAN_BYTES.saturating_sub(all.len());
    let mut end = text.len().min(room);
    while end > 0 && !text.is_char_boundary(end) {
        end -= 1;
    }
    all.push_str(&text[..end]);
    all.push('\n');
}

/// Whether `text` names an enforced spend limit (non-retryable billing refusal).
pub fn is_enforced_spend_limit(text: &str) -> bool {
    let lower = normalize_ascii_lower(text);
    [
        "enforced_spend_limit_reached",
        "enforced spend limit reached",
        "enforcedspendlimitreached",
    ]
    .iter()
    .any(|needle| word(&lower, needle))
}

#[derive(Default)]
struct JsonFacts {
    status: Option<u16>,
    retry_delay_ms: Option<i64>,
    quota_reset_delay_ms: Option<i64>,
    /// `(reset_at_ms, dedicated_limit_key)`.
    reset_at_ms: Option<(i64, bool)>,
}

impl JsonFacts {
    fn walk(
        &mut self,
        value: &Value,
        depth: usize,
        budget: &mut usize,
        text: &mut String,
        now_ms: i64,
    ) {
        if depth > MAX_JSON_DEPTH || *budget == 0 {
            return;
        }
        *budget -= 1;
        match value {
            Value::String(s) => push_bounded(text, s),
            Value::Array(items) => {
                for item in items {
                    self.walk(item, depth + 1, budget, text, now_ms);
                }
            }
            Value::Object(map) => {
                for (key, value) in map {
                    match key.as_str() {
                        "code" | "status" | "statusCode" | "status_code" | "httpStatusCode"
                            if self.status.is_none() =>
                        {
                            self.status = value
                                .as_u64()
                                .and_then(|n| u16::try_from(n).ok())
                                .filter(|n| (400..600).contains(n));
                        }
                        "retryDelay" | "retry_delay" if self.retry_delay_ms.is_none() => {
                            self.retry_delay_ms = json_wait_ms(value);
                        }
                        "quotaResetDelay" | "quota_reset_delay"
                            if self.quota_reset_delay_ms.is_none() =>
                        {
                            self.quota_reset_delay_ms = json_wait_ms(value);
                        }
                        "quota_reset_time"
                        | "quotaResetTime"
                        | "usage_limit_reset_at"
                        | "usageLimitResetAt"
                            if !self.reset_at_ms.is_some_and(|(_, dedicated)| dedicated) =>
                        {
                            if let Some(ms) = json_reset_at_ms(value, now_ms) {
                                self.reset_at_ms = Some((ms, true));
                            }
                        }
                        "reset_at" | "resets_at" | "resetAt" | "resetsAt"
                            if self.reset_at_ms.is_none() =>
                        {
                            if let Some(ms) = json_reset_at_ms(value, now_ms) {
                                self.reset_at_ms = Some((ms, false));
                            }
                        }
                        _ => {}
                    }
                    self.walk(value, depth + 1, budget, text, now_ms);
                }
            }
            _ => {}
        }
    }
}

/// Bounds an absolute reset timestamp to `(now_ms, now_ms + MAX_STATED_WAIT_MS]`.
fn clamp_future_reset_ms(at_ms: i64, now_ms: i64) -> Option<i64> {
    (at_ms > now_ms).then(|| at_ms.min(now_ms.saturating_add(MAX_STATED_WAIT_MS)))
}

/// Parses a Unix epoch timestamp (seconds >= 1e9 or milliseconds >= 1e12).
fn epoch_to_ms(raw: f64, now_ms: i64) -> Option<i64> {
    if !raw.is_finite() || raw < 1_000_000_000.0 {
        return None;
    }
    let ms = if raw >= 1_000_000_000_000.0 {
        raw.round() as i64
    } else if raw < 100_000_000_000.0 {
        (raw * 1000.0).round() as i64
    } else {
        return None;
    };
    clamp_future_reset_ms(ms, now_ms)
}

fn parse_reset_token(token: &str, now_ms: i64) -> Option<i64> {
    let trimmed = token.trim_matches(|c: char| {
        c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}' | '.')
    });
    if trimmed.is_empty() {
        return None;
    }
    if let Some(ms) = crate::parse_rfc3339_ms(trimmed) {
        return clamp_future_reset_ms(ms, now_ms);
    }
    if trimmed.bytes().all(|b| b.is_ascii_digit()) {
        return epoch_to_ms(trimmed.parse::<f64>().ok()?, now_ms);
    }
    None
}

fn json_reset_at_ms(value: &Value, now_ms: i64) -> Option<i64> {
    match value {
        Value::String(s) => parse_reset_token(s, now_ms),
        Value::Number(n) => epoch_to_ms(n.as_f64()?, now_ms),
        _ => None,
    }
}

/// Whether `lower` carries explicit usage/rate/quota limit evidence justifying HTTP 400 promotion.
fn has_usage_limit_evidence(lower: &str) -> bool {
    const CUES: &[&str] = &[
        "usage limit",
        "usage_limit",
        "usagelimit",
        "rate limit",
        "rate_limit",
        "ratelimit",
        "session limit",
        "weekly limit",
        "extra usage",
        "quota",
        "too many requests",
        "resource_exhausted",
    ];
    CUES.iter().any(|cue| word(lower, cue))
}

/// An explicit absolute reset timestamp in error text: `"resets at 2027-01-02T15:00:00Z"`,
/// `"resets_at": "2027-01-02T15:00:00Z"`, `"resetsAt": 1800000000`. Returns `(ms, dedicated_key)`.
fn stated_reset_at_ms(original: &str, lower: &str, now_ms: i64) -> Option<(i64, bool)> {
    const LEADS: &[(&str, bool)] = &[
        ("quota_reset_time", true),
        ("quotaresettime", true),
        ("usage_limit_reset_at", true),
        ("usagelimitresetat", true),
        ("resets at ", false),
        ("reset at ", false),
        ("resets_at", false),
        ("reset_at", false),
        ("resetsat", false),
        ("resetat", false),
    ];
    for (lead, dedicated) in LEADS {
        for (at, _) in lower.match_indices(lead) {
            if at > 0
                && lower[..at]
                    .chars()
                    .next_back()
                    .is_some_and(|c| c.is_ascii_alphanumeric() || c == '_')
            {
                continue;
            }
            let after = at + lead.len();
            let Some(tail) = original.get(after..) else {
                continue;
            };
            let rest = tail.trim_start_matches([' ', ':', '=', '"', '\'']);
            let end = rest
                .find(|c: char| {
                    c.is_whitespace() || matches!(c, '"' | '\'' | ',' | ';' | ')' | ']' | '}')
                })
                .unwrap_or(rest.len());
            if let Some(ms) = parse_reset_token(&rest[..end], now_ms) {
                return Some((ms, *dedicated));
            }
        }
    }
    None
}

/// A protobuf duration: "12.5s" or {"seconds": 12, "nanos": 0}.
fn json_wait_ms(value: &Value) -> Option<i64> {
    match value {
        Value::String(s) => wait_ms(&s.to_ascii_lowercase()),
        Value::Object(map) => {
            let seconds = map.get("seconds")?;
            let seconds = seconds
                .as_f64()
                .or_else(|| seconds.as_str().and_then(|s| s.parse().ok()))?;
            positive_ms(seconds * 1000.0)
        }
        _ => None,
    }
}

fn positive_ms(ms: f64) -> Option<i64> {
    (ms.is_finite() && ms > 0.0).then(|| ms.min(MAX_STATED_WAIT_MS as f64).ceil() as i64)
}

/// The wait after "retry after", "resets in" and the like, else a Retry-After header's seconds.
fn stated_wait_ms(lower: &str) -> Option<i64> {
    const LEADS: &[&str] = &[
        "retry after ",
        "retry in ",
        "reset after ",
        "resets after ",
        "reset in ",
        "resets in ",
        "try again in ",
        "try again after ",
    ];
    for lead in LEADS {
        for (at, _) in lower.match_indices(lead) {
            if let Some(ms) = wait_ms(&lower[at + lead.len()..]) {
                return Some(ms);
            }
        }
    }
    let at = lower.find("retry-after")?;
    let rest = lower[at + "retry-after".len()..].trim_start_matches([' ', ':', '=', '"']);
    let digits: String = rest.chars().take_while(char::is_ascii_digit).collect();
    positive_ms(digits.parse::<f64>().ok()? * 1000.0)
}

/// "1h 2m 3s", "12.5s", "3 hours and 5 minutes" at the start of text. A number without a unit is no wait.
fn wait_ms(text: &str) -> Option<i64> {
    let mut rest = text.trim_start();
    let mut total = 0.0;
    let mut found = false;
    loop {
        let digits = rest
            .find(|c: char| !c.is_ascii_digit() && c != '.')
            .unwrap_or(rest.len());
        let Ok(amount) = rest[..digits].parse::<f64>() else {
            break;
        };
        let tail = rest[digits..].trim_start();
        let unit_len = tail
            .find(|c: char| !c.is_ascii_alphabetic())
            .unwrap_or(tail.len());
        let factor = match &tail[..unit_len] {
            "ms" | "millisecond" | "milliseconds" => 1.0,
            "s" | "sec" | "secs" | "second" | "seconds" => 1000.0,
            "m" | "min" | "mins" | "minute" | "minutes" => 60_000.0,
            "h" | "hr" | "hrs" | "hour" | "hours" => 3_600_000.0,
            "d" | "day" | "days" => 86_400_000.0,
            _ => break,
        };
        total += amount * factor;
        found = true;
        rest = tail[unit_len..].trim_start_matches([' ', ',']);
        rest = rest.strip_prefix("and ").unwrap_or(rest);
    }
    found.then(|| positive_ms(total)).flatten()
}

const STATUS_LEADS: &[&str] = &[
    "http ",
    "http/1.1 ",
    "http/2 ",
    "http_status ",
    "http_status: ",
    "http_status=",
    "status ",
    "status: ",
    "status=",
    "status code ",
    "status code: ",
    "statuscode ",
    "statuscode: ",
    "statuscode=",
    "status_code ",
    "status_code: ",
    "status_code=",
    "error_code ",
    "error_code: ",
    "error_code=",
    "errorcode ",
    "errorcode: ",
    "errorcode=",
    "code ",
    "code: ",
    "code=",
    "error ",
    "error: ",
];

const STATUS_TAILS: &[(u16, &str)] = &[
    (401, " unauthorized"),
    (402, " payment required"),
    (403, " forbidden"),
    (403, " permission_denied"),
    (429, " too many requests"),
    (429, " too many tokens"),
    (429, " resource_exhausted"),
    (429, " rate limit"),
    (429, " rate limits"),
    (429, " rate limited"),
    (429, " rate exceeded"),
];

fn normalize_ascii_lower(text: &str) -> std::borrow::Cow<'_, str> {
    if text.bytes().any(|b| b.is_ascii_uppercase()) {
        std::borrow::Cow::Owned(text.to_ascii_lowercase())
    } else {
        std::borrow::Cow::Borrowed(text)
    }
}

fn has_stated_status_lower(lower: &str, status: u16) -> bool {
    let number = status.to_string();
    STATUS_LEADS
        .iter()
        .any(|lead| word(lower, &format!("{lead}{number}")))
        || STATUS_TAILS
            .iter()
            .any(|(of, tail)| *of == status && word(lower, &format!("{number}{tail}")))
}

/// Whether `text` explicitly names HTTP `status` (400..600) with word boundaries
/// (e.g. `"HTTP 429"`, `"status: 401"`, `"401 Unauthorized"`).
pub fn has_stated_http_status(text: &str, status: u16) -> bool {
    if !(400..600).contains(&status) {
        return false;
    }
    let lower = normalize_ascii_lower(text);
    has_stated_status_lower(&lower, status)
}

/// The highest-priority account-relevant HTTP status (`401`, `402`, `403`, `429`, `529`)
/// explicitly named in `text` with word boundaries ("HTTP 403", "status: 429", "401 Unauthorized").
pub fn stated_http_status(text: &str) -> Option<u16> {
    let lower = normalize_ascii_lower(text);
    [401u16, 402, 403, 429, 529]
        .into_iter()
        .find(|&status| has_stated_status_lower(&lower, status))
}

/// Whether needle stands in text with no letter, digit or underscore touching either end.
fn word(text: &str, needle: &str) -> bool {
    let joins = |c: char| c.is_ascii_alphanumeric() || c == '_';
    text.match_indices(needle).any(|(at, _)| {
        !text[..at].chars().next_back().is_some_and(joins)
            && !text[at + needle.len()..].chars().next().is_some_and(joins)
    })
}

/// The first https address of Google in text that carries no personal data or credential.
fn appeal_url(text: &str) -> Option<String> {
    text.match_indices("https://").find_map(|(at, _)| {
        let end = text[at..]
            .find(|c: char| {
                c.is_whitespace()
                    || matches!(c, '"' | '\'' | '<' | '>' | ')' | ']' | '}' | ',' | '\\')
            })
            .map_or(text.len(), |n| at + n);
        let raw = text[at..end].trim_end_matches(['.', ';']);
        if raw.len() > 1024 {
            return None;
        }
        let url = url::Url::parse(raw).ok()?;
        let host = url.host_str()?;
        let known = ["google.com", "forms.gle", "antigravity.google"]
            .iter()
            .any(|d| host == *d || host.strip_suffix(d).is_some_and(|h| h.ends_with('.')));
        let shown = url.as_str();
        let personal = shown.contains('@')
            || shown.to_ascii_lowercase().contains("%40")
            || goat2_secret_redaction::redact_text(shown) != shown;
        (known
            && url.username().is_empty()
            && url.password().is_none()
            && url.port().is_none()
            && !personal)
            .then(|| shown.to_owned())
    })
}

#[cfg(test)]
#[path = "account_signal_tests.rs"]
mod tests;

#[cfg(test)]
mod stated_http_status_tests {
    use super::{AccountSignal, has_stated_http_status, stated_http_status};

    #[test]
    fn stated_http_status_enforces_word_boundaries_and_case_insensitivity() {
        for (text, want) in [
            ("HTTP 401 Unauthorized", Some(401)),
            ("HTTP/2 401", Some(401)),
            ("status=401", Some(401)),
            ("status_code: 401", Some(401)),
            ("http_status: 401", Some(401)),
            ("error_code: 401", Some(401)),
            ("errorCode: 401", Some(401)),
            ("StatusCode 429", Some(429)),
            ("status_code 429", Some(429)),
            ("http_status: 429", Some(429)),
            ("error_code: 429", Some(429)),
            ("errorcode: 429", Some(429)),
            ("429 Rate Limited", Some(429)),
            ("429 rate limit exceeded", Some(429)),
            ("429 rate limits", Some(429)),
            ("429 rate exceeded", Some(429)),
            ("429 too many tokens", Some(429)),
            ("HTTP/1.1 403 Forbidden", Some(403)),
            ("error: 529", Some(529)),
            ("Error 4012: unexpected token", None),
            ("HTTP 4290 custom error", None),
            ("myhttp 429", None),
            ("line 429 too many arguments", None),
            ("open /tmp/build-14291/out", None),
        ] {
            assert_eq!(stated_http_status(text), want, "{text}");
        }

        // Checking a specific status is never shadowed by a higher-priority status in the same text.
        let mixed = "Error 401 while retrying after HTTP 429";
        assert_eq!(stated_http_status(mixed), Some(401));
        assert!(has_stated_http_status(mixed, 401));
        assert!(has_stated_http_status(mixed, 429));
        assert!(!has_stated_http_status(mixed, 403));
        assert!(!has_stated_http_status("HTTP 200 OK", 200));
        assert!(!has_stated_http_status("HTTP 600", 600));

        // In `from_error` (refusals_in_text = false), an earlier text-only 401 must not shadow 429.
        let signal = AccountSignal::from_error(None, &[mixed], None, 0).expect("429 signal");
        assert_eq!(signal.http_status, Some(429));
    }
}
