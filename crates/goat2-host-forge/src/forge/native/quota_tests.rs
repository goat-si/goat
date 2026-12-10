use reqwest::header::{HeaderMap, HeaderValue};

use super::ForgeHttpError;
use super::http::{
    QuotaGuard, QuotaHeaders, QuotaPriority, QuotaSnapshot, ResetKind, reserve_floor,
};

const NOW: u64 = 1_800_000_000_000;
const RESET_SECS: u64 = 1_800_000_600;

fn github(limit: &str, remaining: &str, reset: &str) -> HeaderMap {
    let mut headers = HeaderMap::new();
    for (name, value) in [
        ("x-ratelimit-limit", limit),
        ("x-ratelimit-remaining", remaining),
        ("x-ratelimit-reset", reset),
    ] {
        headers.insert(name, HeaderValue::from_str(value).unwrap());
    }
    headers
}

#[test]
fn the_reserve_is_ten_percent_rounded_up() {
    for (limit, reserve) in [
        (0, 0),
        (1, 1),
        (9, 1),
        (10, 1),
        (11, 2),
        (60, 6),
        (5000, 500),
        (15000, 1500),
    ] {
        assert_eq!(reserve_floor(limit), reserve, "{limit}");
    }
    let snapshot = |remaining| QuotaSnapshot {
        limit: 5000,
        remaining,
        reset_at_ms: NOW,
    };
    assert!(snapshot(501).admits(QuotaPriority::Background));
    assert!(!snapshot(500).admits(QuotaPriority::Background));
    assert!(snapshot(1).admits(QuotaPriority::Interactive));
    assert!(!snapshot(0).admits(QuotaPriority::Interactive));
}

#[test]
fn quota_headers_parse_only_when_complete_and_consistent() {
    let reset = RESET_SECS.to_string();
    assert_eq!(
        QuotaHeaders::GITHUB.parse(&github("5000", "4999", &reset), NOW),
        Some(QuotaSnapshot {
            limit: 5000,
            remaining: 4999,
            reset_at_ms: RESET_SECS * 1000
        })
    );
    for (limit, remaining, reset) in [
        ("0", "0", reset.as_str()),
        ("10", "11", reset.as_str()),
        ("10", "-1", reset.as_str()),
        ("10", "+5", reset.as_str()),
        ("10", "5", "soon"),
        ("1e3", "5", reset.as_str()),
        ("", "5", reset.as_str()),
    ] {
        assert_eq!(
            QuotaHeaders::GITHUB.parse(&github(limit, remaining, reset), NOW),
            None,
            "{limit} {remaining} {reset}"
        );
    }
    let mut missing = github("10", "5", &reset);
    missing.remove("x-ratelimit-reset");
    assert_eq!(QuotaHeaders::GITHUB.parse(&missing, NOW), None);
    let mut repeated = github("10", "5", &reset);
    repeated.append("x-ratelimit-remaining", HeaderValue::from_static("9"));
    assert_eq!(QuotaHeaders::GITHUB.parse(&repeated, NOW), None);
    // GitLab names on a GitHub answer are not a GitHub quota.
    assert_eq!(
        QuotaHeaders::GITLAB.parse(&github("10", "5", &reset), NOW),
        None
    );
    let delta = QuotaHeaders::new("x-l", "x-r", "x-reset", ResetKind::DeltaSeconds);
    let mut headers = HeaderMap::new();
    headers.insert("x-l", HeaderValue::from_static("100"));
    headers.insert("x-r", HeaderValue::from_static("50"));
    headers.insert("x-reset", HeaderValue::from_static("30"));
    assert_eq!(
        delta.parse(&headers, NOW).unwrap().reset_at_ms,
        NOW + 30_000
    );
}

#[test]
fn the_first_request_is_a_lone_canary() {
    let guard = QuotaGuard::new(QuotaHeaders::GITHUB);
    let canary = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    assert!(canary.is_canary());
    assert_eq!(
        guard
            .admit("cred", QuotaPriority::Interactive, NOW)
            .unwrap_err(),
        ForgeHttpError::QuotaPending
    );
    // Another credential has its own canary.
    assert!(
        guard
            .admit("other", QuotaPriority::Background, NOW)
            .unwrap()
            .is_canary()
    );
    // A canary that never got an answer hands the role to the next request.
    drop(canary);
    let canary = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    assert!(canary.is_canary());
    canary.observe(&github("100", "50", &RESET_SECS.to_string()), NOW);
    let next = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    assert!(!next.is_canary());
    assert_eq!(guard.snapshot("cred").unwrap().remaining, 49);
}

#[test]
fn background_requests_stop_at_the_reserve_and_interactive_ones_at_zero() {
    let guard = QuotaGuard::new(QuotaHeaders::GITHUB);
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&github("100", "12", &RESET_SECS.to_string()), NOW);
    // 12 -> 11 -> refused at 10 (the reserve of a 100 limit).
    let _a = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    let _b = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    assert_eq!(
        guard
            .admit("cred", QuotaPriority::Background, NOW)
            .unwrap_err(),
        ForgeHttpError::RateLimited {
            retry_at: Some(RESET_SECS * 1000)
        }
    );
    for _ in 0..10 {
        guard
            .admit("cred", QuotaPriority::Interactive, NOW)
            .unwrap();
    }
    assert!(matches!(
        guard.admit("cred", QuotaPriority::Interactive, NOW),
        Err(ForgeHttpError::RateLimited { .. })
    ));
    // After the reset the window is unknown again: one canary.
    let after = RESET_SECS * 1000;
    assert!(
        guard
            .admit("cred", QuotaPriority::Background, after)
            .unwrap()
            .is_canary()
    );
}

#[test]
fn an_answer_never_raises_the_local_count_within_one_window() {
    let guard = QuotaGuard::new(QuotaHeaders::GITHUB);
    let reset = RESET_SECS.to_string();
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&github("100", "50", &reset), NOW);
    let first = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    let _second = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    // The first answer was counted before the second left: the local 48 stays.
    first.observe(&github("100", "49", &reset), NOW);
    assert_eq!(guard.snapshot("cred").unwrap().remaining, 48);
}

#[test]
fn an_answer_without_quota_headers_fails_closed_for_the_cooldown() {
    let guard = QuotaGuard::with_cooldown(QuotaHeaders::GITHUB, 60_000);
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&HeaderMap::new(), NOW);
    for priority in [QuotaPriority::Background, QuotaPriority::Interactive] {
        assert_eq!(
            guard.admit("cred", priority, NOW + 59_999).unwrap_err(),
            ForgeHttpError::QuotaUnverified
        );
    }
    assert!(
        guard
            .admit("cred", QuotaPriority::Background, NOW + 60_000)
            .unwrap()
            .is_canary()
    );
    // A known window that later loses its headers is unverified too.
    let guard = QuotaGuard::new(QuotaHeaders::GITHUB);
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&github("100", "90", &RESET_SECS.to_string()), NOW);
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&github("100", "90", "later"), NOW);
    assert_eq!(
        guard
            .admit("cred", QuotaPriority::Interactive, NOW)
            .unwrap_err(),
        ForgeHttpError::QuotaUnverified
    );
}

#[test]
fn answers_from_before_a_failed_verification_cannot_lift_it() {
    let guard = QuotaGuard::new(QuotaHeaders::GITHUB);
    let reset = RESET_SECS.to_string();
    guard
        .admit("cred", QuotaPriority::Background, NOW)
        .unwrap()
        .observe(&github("100", "90", &reset), NOW);
    let first = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    let second = guard.admit("cred", QuotaPriority::Background, NOW).unwrap();
    first.observe(&HeaderMap::new(), NOW);
    // The second answer is well formed but was admitted before the failure: still refused.
    second.observe(&github("100", "88", &reset), NOW);
    assert_eq!(
        guard
            .admit("cred", QuotaPriority::Background, NOW)
            .unwrap_err(),
        ForgeHttpError::QuotaUnverified
    );
    assert_eq!(guard.snapshot("cred"), None);
    // After the cooldown only the new canary's answer counts; an old canary's drop changes nothing.
    let later = NOW + super::http::DEFAULT_UNVERIFIED_COOLDOWN_MS;
    let canary = guard
        .admit("cred", QuotaPriority::Background, later)
        .unwrap();
    assert!(canary.is_canary());
    canary.observe(&github("100", "80", &reset), later);
    assert_eq!(guard.snapshot("cred").unwrap().remaining, 80);
}
