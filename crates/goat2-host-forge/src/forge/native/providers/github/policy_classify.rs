//! How a GitHub answer is classified (v1 `isRateLimited`, `rateLimitKind`, `retryAtFrom`) and
//! the value-free labels the spend report keeps (`restRouteTemplate`, operation labels).

use reqwest::header::HeaderMap;

use super::{LimitKind, header};

/// `retryAtFromHeader`: seconds from now, or an HTTP date in the future.
pub(crate) fn retry_at_from_header(value: Option<&str>, now: u64) -> Option<u64> {
    let value = value?.trim();
    if !value.is_empty() && value.bytes().all(|b| b.is_ascii_digit()) {
        let seconds: u64 = value.parse().ok()?;
        return seconds
            .checked_mul(1000)
            .and_then(|ms| ms.checked_add(now))
            .filter(|v| *v <= 9_007_199_254_740_991);
    }
    let parsed = chrono::DateTime::parse_from_rfc2822(value)
        .or_else(|_| chrono::DateTime::parse_from_rfc3339(value))
        .ok()?;
    let at = u64::try_from(parsed.timestamp_millis()).ok()?;
    (at > now).then_some(at)
}

/// `retryAtFrom`: `retry-after`, else `x-ratelimit-reset` when it is in the future.
pub(crate) fn retry_at_from(headers: &HeaderMap, now: u64) -> Option<u64> {
    if let Some(at) = retry_at_from_header(header(headers, "retry-after"), now) {
        return Some(at);
    }
    let reset: f64 = header(headers, "x-ratelimit-reset")?.trim().parse().ok()?;
    let reset = reset * 1000.0;
    (reset.is_finite() && reset > now as f64).then_some(reset as u64)
}

fn names_limit(text: &str) -> bool {
    let lower = text.to_ascii_lowercase();
    lower.contains("rate limit") || lower.contains("abuse detection mechanism")
}

fn says_exceeded(message: &str) -> bool {
    let lower = message.to_ascii_lowercase();
    lower.contains("rate limit exceeded") || lower.contains("rate limit already exceeded")
}

/// One GraphQL error's `type` and `message`.
pub(crate) struct GraphqlErrorView<'a> {
    pub kind: Option<&'a str>,
    pub message: Option<&'a str>,
}

/// v1 `isRateLimited`.
pub(crate) fn is_rate_limited(
    status: u16,
    headers: &HeaderMap,
    errors: Option<&[GraphqlErrorView<'_>]>,
    body: &str,
) -> bool {
    let remaining_zero = header(headers, "x-ratelimit-remaining") == Some("0");
    status == 429
        || errors.is_some_and(|errors| {
            remaining_zero
                || errors
                    .iter()
                    .any(|e| e.kind == Some("RATE_LIMITED") || e.message.is_some_and(says_exceeded))
        })
        || (status == 403
            && (remaining_zero
                || names_limit(body)
                || errors
                    .unwrap_or_default()
                    .iter()
                    .any(|e| e.message.is_some_and(names_limit))))
}

/// v1 `rateLimitKind`.
pub(crate) fn rate_limit_kind(
    headers: &HeaderMap,
    body: &str,
    errors: Option<&[GraphqlErrorView<'_>]>,
) -> LimitKind {
    let secondary = |text: &str| {
        let lower = text.to_ascii_lowercase();
        lower.contains("secondary rate limit") || lower.contains("abuse detection mechanism")
    };
    let errors = errors.unwrap_or_default();
    if secondary(body) || errors.iter().any(|e| e.message.is_some_and(secondary)) {
        return LimitKind::Secondary;
    }
    if header(headers, "x-ratelimit-remaining") == Some("0")
        || errors
            .iter()
            .any(|e| e.kind == Some("RATE_LIMITED") || e.message.is_some_and(says_exceeded))
    {
        return LimitKind::Primary;
    }
    LimitKind::Secondary
}

const ROUTE_WORDS: &[&str] = &[
    "repos",
    "pulls",
    "issues",
    "comments",
    "reviews",
    "requested_reviewers",
    "commits",
    "check-runs",
    "check-suites",
    "status",
    "statuses",
    "actions",
    "runs",
    "jobs",
    "logs",
    "workflows",
    "dispatches",
    "rerun",
    "rerun-failed-jobs",
    "contents",
    "cancel",
    "approve",
    "pending_deployments",
    "deployments",
    "environments",
    "git",
    "refs",
    "ref",
    "compare",
    "branches",
    "protection",
    "required_status_checks",
    "rules",
    "rulesets",
    "labels",
    "assignees",
    "milestones",
    "merge",
    "files",
    "events",
    "timeline",
    "reactions",
    "user",
    "users",
    "search",
    "code",
    "rate_limit",
    "collaborators",
    "permission",
    "approvals",
    "artifacts",
    "attempts",
    "annotations",
    "update-branch",
    "readme",
    "orgs",
    "installation",
    "installations",
    "app",
    "graphql",
    "dismissals",
    "replies",
    "merges",
    "blobs",
    "trees",
    "tags",
    "releases",
    "hooks",
    "forks",
    "pull",
    "parent",
    "check-run",
    "suites",
    "branch",
];

/// v1 `restRouteTemplate`: `METHOD /route/{template}` with no id, path or branch kept.
pub(crate) fn rest_route_template(method: &str, pathname: &str) -> String {
    let mut segments: Vec<&str> = pathname.split('/').filter(|s| !s.is_empty()).collect();
    if segments.first() == Some(&"api") && segments.get(1) == Some(&"v3") {
        segments.drain(..2);
    }
    let mut out: Vec<&str> = Vec::new();
    let mut index = 0;
    while index < segments.len() && out.len() < 12 {
        let segment = segments[index];
        let previous = out.last().copied();
        if previous == Some("repos") && index + 1 < segments.len() {
            out.extend(["{owner}", "{repo}"]);
            index += 2;
            continue;
        }
        if previous == Some("contents") {
            out.push("{path}");
            break;
        }
        if previous == Some("compare") {
            out.push("{range}");
            break;
        }
        if previous == Some("branches") {
            out.push("{branch}");
            break;
        }
        if matches!(previous, Some("ref" | "refs")) && out.len() >= 2 && out[out.len() - 2] == "git"
        {
            out.push("{ref}");
            break;
        }
        if !segment.is_empty() && segment.bytes().all(|b| b.is_ascii_digit()) {
            out.push("{n}");
        } else if segment.len() == 40 && segment.bytes().all(|b| b.is_ascii_hexdigit()) {
            out.push("{sha}");
        } else if ROUTE_WORDS.contains(&segment) {
            out.push(segment);
        } else {
            out.push("{}");
        }
        index += 1;
    }
    let verb = if matches!(method, "GET" | "POST" | "PUT" | "PATCH" | "DELETE") {
        method
    } else {
        "OTHER"
    };
    format!("{verb} /{}", out.join("/"))
}

/// A helper-safe operation label: `[A-Za-z][A-Za-z0-9_.]{0,63}`, else `unknown`.
pub(crate) fn operation_label(operation: &str) -> String {
    let mut chars = operation.chars();
    let valid = chars.next().is_some_and(|c| c.is_ascii_alphabetic())
        && operation.len() <= 64
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.');
    if valid {
        operation.to_owned()
    } else {
        "unknown".to_owned()
    }
}
