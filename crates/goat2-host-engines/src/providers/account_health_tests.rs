use super::*;
use goat2_contracts::{AccountClosedReason as R, AccountHealthStatus as S};
use serde_json::json;

const NOW: i64 = 1_900_000_000_000;
const HOUR: i64 = 60 * MINUTE_MS;

fn signal(status: Option<u16>, text: &str) -> AccountSignal {
    AccountSignal::from_error(status, &[text], None, NOW).expect("an account signal")
}

fn verdict(driver: &str, model: Option<&str>, status: Option<u16>, text: &str) -> Option<Verdict> {
    let signal = AccountSignal::from_error(status, &[text], None, NOW)?;
    classify(driver, model, &signal, NOW)
}

fn facts<'a>(driver: &'a str, usage: Option<&'a ProviderUsageSnapshot>) -> AccountFacts<'a> {
    AccountFacts {
        driver,
        instance_id: driver,
        paused: false,
        signed_out: false,
        usage,
        allow_extra_credits: false,
        duplicate_of: None,
        model: None,
        now_ms: NOW,
    }
}

fn codex_usage(primary: f64, credits: serde_json::Value) -> ProviderUsageSnapshot {
    let mut raw = json!({
        "providerInstanceId": "codex",
        "checkedAt": goat2_engine_api::rfc3339_ms(NOW),
        "windows": [
            {"id": "primary", "kind": "session", "label": "Session", "usedPercent": primary,
             "resetsAt": goat2_engine_api::rfc3339_ms(NOW + HOUR)},
            {"id": "secondary", "kind": "weekly", "label": "Weekly", "usedPercent": 40.0,
             "resetsAt": goat2_engine_api::rfc3339_ms(NOW + 50 * HOUR)},
        ],
    });
    if !credits.is_null() {
        raw["credits"] = credits;
    }
    serde_json::from_value(raw).unwrap()
}

/// Every driver's errors, with the reason and whether retrying is pointless.
#[test]
fn errors_of_every_provider_are_classified() {
    let terminal = true;
    for (driver, status, text, want) in [
        (
            "claudeAgent",
            Some(403),
            "oauth_organization_disabled",
            Some((R::OrgDisabled, terminal)),
        ),
        (
            "claudeAgent",
            None,
            "account_deactivated",
            Some((R::AccountDeactivated, terminal)),
        ),
        (
            "claudeAgent",
            Some(403),
            "subscription_expired",
            Some((R::AccountDeactivated, terminal)),
        ),
        (
            "claudeAgent",
            Some(403),
            "plan_downgraded",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "claudeAgent",
            Some(403),
            "account_permission_denied",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "claudeAgent",
            Some(401),
            "OAuth token revoked",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "claudeAgent",
            Some(403),
            "scope user:profile required",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "claudeAgent",
            Some(402),
            "",
            Some((R::BillingRefused, terminal)),
        ),
        ("claudeAgent", Some(429), "", Some((R::RateLimited, false))),
        ("claudeAgent", Some(529), "Overloaded", None),
        (
            "claudeAgent",
            Some(529),
            "resets in 5m",
            Some((R::RateLimited, false)),
        ),
        ("claudeAgent", Some(403), "model not allowed", None),
        (
            "codex",
            None,
            "usageLimitExceeded",
            Some((R::QuotaExhausted, false)),
        ),
        (
            "codex",
            None,
            "rateLimitExceeded",
            Some((R::RateLimited, false)),
        ),
        (
            "codex",
            None,
            "subscription_sharing_limit_reached",
            Some((R::QuotaExhausted, false)),
        ),
        (
            "codex",
            None,
            "apiKeySpendLimitExceeded",
            Some((R::BillingRefused, terminal)),
        ),
        (
            "codex",
            None,
            "gatewaySpendLimitExceeded",
            Some((R::BillingRefused, terminal)),
        ),
        (
            "codex",
            None,
            "workspace_owner_credits_depleted",
            Some((R::QuotaExhausted, false)),
        ),
        (
            "codex",
            None,
            "invalid_grant",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "codex",
            None,
            "refresh_token_invalidated",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "codex",
            None,
            "token_invalidated",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "codex",
            None,
            "refresh_token_reused",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "codex",
            None,
            "deactivated_workspace",
            Some((R::AccountDeactivated, terminal)),
        ),
        (
            "antigravity",
            Some(403),
            "PERMISSION_DENIED TOS_VIOLATION",
            Some((R::AccountDeactivated, terminal)),
        ),
        (
            "antigravity",
            Some(403),
            "VALIDATION_REQUIRED",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "antigravity",
            None,
            "Please verify your account to continue",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "antigravity",
            Some(403),
            "forbidden",
            Some((R::RateLimited, false)),
        ),
        ("antigravity", Some(401), "", Some((R::RateLimited, false))),
        (
            "antigravity",
            Some(429),
            "RESOURCE_EXHAUSTED",
            Some((R::QuotaExhausted, false)),
        ),
        (
            "antigravity",
            Some(401),
            "Please sign in to view account usage",
            None,
        ),
        ("grok", None, "rate_limit", Some((R::RateLimited, false))),
        ("grok", Some(403), "blocked WKE=privacy-mode: legacy", None),
        (
            "grok",
            Some(403),
            "token has been revoked",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "cursor",
            Some(429),
            "RateLimitError",
            Some((R::RateLimited, false)),
        ),
        (
            "cursor",
            None,
            "ACCESS_REFUSED",
            Some((R::NeedsReauth, terminal)),
        ),
        ("cursor", Some(401), "", Some((R::NeedsReauth, terminal))),
        ("opencode", Some(429), "", Some((R::RateLimited, false))),
        (
            "opencode",
            Some(402),
            "",
            Some((R::BillingRefused, terminal)),
        ),
        ("opencode", Some(401), "", Some((R::NeedsReauth, terminal))),
        ("opencode", Some(403), "", None),
        (
            "pi",
            None,
            "Pi usage limit reached.",
            Some((R::QuotaExhausted, false)),
        ),
        (
            "muse",
            None,
            "Muse stopped: the provider account needs billing or credits.",
            Some((R::BillingRefused, terminal)),
        ),
        ("fx", Some(403), "", Some((R::NeedsReauth, terminal))),
        (
            "acpRegistry",
            Some(401),
            "",
            Some((R::NeedsReauth, terminal)),
        ),
        (
            "acpRegistry",
            None,
            "quota exceeded",
            Some((R::QuotaExhausted, false)),
        ),
    ] {
        let got = verdict(driver, None, status, text).map(|v| (v.reason, v.terminal));
        assert_eq!(got, want, "{driver} {status:?} {text}");
    }
}

#[test]
fn a_terminal_error_closes_at_once_and_a_later_limit_does_not_reopen_it() {
    let mut book = CooldownBook::default();
    let revoked = verdict("codex", None, None, "refresh_token_reused").unwrap();
    assert!(book.record("codex", "codex", revoked, NOW));
    let health = evaluate(&book, &facts("codex", None));
    assert_eq!(health.status, S::Closed);
    assert_eq!(health.closed_reason, Some(R::NeedsReauth));
    let limit = verdict("codex", None, Some(429), "retry after 5s").unwrap();
    assert!(!book.record("codex", "codex", limit, NOW));
    assert_eq!(evaluate(&book, &facts("codex", None)), health);
    // A turn that completes, or a day, lets it be tried again.
    let later = AccountFacts {
        now_ms: NOW + QUARANTINE_RECHECK_MS,
        ..facts("codex", None)
    };
    assert_eq!(evaluate(&book, &later).status, S::Open);
    assert!(book.worked("codex", None));
    assert_eq!(evaluate(&book, &facts("codex", None)).status, S::Open);
}

#[test]
fn a_stated_reset_replaces_an_estimate_and_never_the_other_way() {
    let mut book = CooldownBook::default();
    let until = |book: &CooldownBook| evaluate(book, &facts("grok", None)).cooldown_until;
    let at = |ms| Some(goat2_engine_api::rfc3339_ms(ms));
    let read = |text: &str| classify("grok", None, &signal(Some(429), text), NOW).unwrap();
    book.record("grok", "grok", read("quota exceeded"), NOW);
    assert_eq!(until(&book), at(NOW + QUOTA_ESTIMATE_MS));
    // Shorter than the estimate, and stated by the provider.
    book.record("grok", "grok", read("quota exceeded, retry after 30s"), NOW);
    assert_eq!(until(&book), at(NOW + 30_000));
    assert!(!book.record("grok", "grok", read("quota exceeded"), NOW));
    assert_eq!(until(&book), at(NOW + 30_000));
    book.record("grok", "grok", read("quota exceeded, retry after 2h"), NOW);
    assert_eq!(until(&book), at(NOW + 2 * HOUR));
    // A turn that began before the limit and ended after it does not lift a stated reset.
    assert!(!book.worked("grok", None));
}

#[test]
fn a_new_sign_in_ends_only_its_own_cooldowns() {
    let mut book = CooldownBook::default();
    let limit = || {
        classify(
            "codex",
            None,
            &signal(None, "usageLimitExceeded retry after 3h"),
            NOW,
        )
        .unwrap()
    };
    book.record("codex", "codex", limit(), NOW);
    book.record("codex", "codex_work", limit(), NOW);
    let of = |book: &CooldownBook, id| {
        evaluate(
            book,
            &AccountFacts {
                instance_id: id,
                ..facts("codex", None)
            },
        )
    };
    book.bump_generation("codex");
    assert_eq!(of(&book, "codex").status, S::Open);
    assert_eq!(of(&book, "codex").credential_generation, Some(1));
    assert_eq!(of(&book, "codex_work").status, S::Cooldown);
}

#[test]
fn the_file_keeps_live_cooldowns_and_drops_stale_ones() {
    let mut book = CooldownBook::default();
    book.bump_generation("codex");
    book.note_account("codex", "acct1_a");
    let limit = |text| classify("codex", None, &signal(None, text), NOW).unwrap();
    book.record(
        "codex",
        "codex",
        limit("usageLimitExceeded retry after 3h"),
        NOW,
    );
    book.record(
        "codex",
        "codex_work",
        limit("usageLimitExceeded retry after 1m"),
        NOW,
    );
    let bytes = serde_json::to_vec(&book.to_file()).unwrap();
    let open = |at| CooldownBook::from_file(serde_json::from_slice(&bytes).unwrap(), at);
    let mut again = open(NOW + HOUR);
    let of = |book: &CooldownBook, id| {
        evaluate(
            book,
            &AccountFacts {
                instance_id: id,
                now_ms: NOW + HOUR,
                ..facts("codex", None)
            },
        )
    };
    assert_eq!(of(&again, "codex").status, S::Cooldown);
    assert_eq!(of(&again, "codex_work").status, S::Open);
    // The same account after a restart keeps it; another one, signed in while GOAT was closed, does not.
    again.note_account("codex", "acct1_a");
    assert_eq!(of(&again, "codex").status, S::Cooldown);
    again.note_account("codex", "acct1_b");
    assert_eq!(of(&again, "codex").status, S::Open);
    // An entry of an older sign-in is not read back.
    let mut raw: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
    raw["generations"]["codex"] = json!(7);
    let book = CooldownBook::from_file(serde_json::from_value(raw).unwrap(), NOW + HOUR);
    assert_eq!(of(&book, "codex").status, S::Open);
}

#[test]
fn a_model_family_limit_leaves_the_other_family_open() {
    let mut book = CooldownBook::default();
    let gemini = verdict(
        "antigravity",
        Some("gemini-3-pro"),
        Some(429),
        "RESOURCE_EXHAUSTED",
    )
    .unwrap();
    assert_eq!(gemini.bucket, "gemini");
    let other = verdict("antigravity", Some("claude-opus-5"), Some(429), "").unwrap();
    assert_eq!(other.bucket, "3p");
    book.record("antigravity", "antigravity", gemini, NOW);
    let of = |model| {
        let base = facts("antigravity", None);
        evaluate(&book, &AccountFacts { model, ..base })
    };
    assert_eq!(of(Some("gemini-3-pro")).status, S::Cooldown);
    assert_eq!(of(Some("claude-opus-5")).status, S::Open);
    let whole = of(None);
    assert_eq!(
        (whole.status.clone(), whole.cooldown_bucket.as_deref()),
        (S::Open, Some("gemini"))
    );
    assert!(worth_showing(&whole));
    // Claude names the bucket itself.
    let opus = AccountSignal::usage_limit(None).with_bucket(Some("seven_day_opus"));
    let bucket = classify("claudeAgent", None, &opus, NOW).unwrap().bucket;
    assert!(bucket_covers(&bucket, Some("claude-opus-5-6")));
    assert!(!bucket_covers(&bucket, Some("claude-sonnet-5")));
    assert!(bucket_covers("five_hour", Some("claude-sonnet-5")));
    // One OpenCode instance holds several upstream accounts.
    let up = verdict("opencode", Some("anthropic/claude"), Some(401), "")
        .unwrap()
        .bucket;
    assert!(bucket_covers(&up, Some("anthropic/other")) && !bucket_covers(&up, Some("openai/gpt")));
}

#[test]
fn codex_credits_are_kept_unless_the_person_allows_them() {
    let book = CooldownBook::default();
    let health = |usage: &ProviderUsageSnapshot, allow| {
        evaluate(
            &book,
            &AccountFacts {
                allow_extra_credits: allow,
                ..facts("codex", Some(usage))
            },
        )
    };
    let positive = codex_usage(
        100.0,
        json!({"hasCredits": true, "unlimited": false, "balance": "12.50"}),
    );
    let off = health(&positive, false);
    assert_eq!(
        (off.status.clone(), off.closed_reason.clone()),
        (S::Closed, Some(R::CreditsProtected))
    );
    assert_eq!(off.cooldown_bucket.as_deref(), Some("primary"));
    let on = health(&positive, true);
    assert_eq!(
        (on.status.clone(), on.closed_reason.clone()),
        (S::CreditsActive, None)
    );
    assert!(takes_work(&on) && !takes_work(&off));
    let unlimited = codex_usage(100.0, json!({"hasCredits": true, "unlimited": true}));
    assert_eq!(health(&unlimited, true).status, S::CreditsActive);
    // Nothing to spend: an ordinary used-up limit, whatever the setting.
    for credits in [
        json!(null),
        json!({"hasCredits": true, "unlimited": false, "balance": "0"}),
        json!({"hasCredits": false, "unlimited": true, "balance": "5"}),
    ] {
        let usage = codex_usage(100.0, credits);
        let shut = health(&usage, true);
        assert_eq!(
            (shut.status, shut.closed_reason),
            (S::Cooldown, Some(R::QuotaExhausted))
        );
    }
    // Plan usage left: open, and credits are not in play.
    assert_eq!(
        health(
            &codex_usage(99.0, json!({"hasCredits": true, "unlimited": true})),
            false
        )
        .status,
        S::Open
    );
    // Credits in use, then the provider limits the account: closed until that ends.
    let mut limited = CooldownBook::default();
    limited.record(
        "codex",
        "codex",
        verdict("codex", None, Some(429), "retry after 5m").unwrap(),
        NOW,
    );
    let allowed = AccountFacts {
        allow_extra_credits: true,
        ..facts("codex", Some(&positive))
    };
    assert_eq!(evaluate(&limited, &allowed).status, S::Cooldown);
}

#[test]
fn percentages_close_only_providers_that_stop_at_them() {
    let mut usage = codex_usage(100.0, json!(null));
    assert_eq!(
        evaluate(&CooldownBook::default(), &facts("cursor", Some(&usage))).status,
        S::Open
    );
    assert!(!shows_no_spent_window("codex", &usage, NOW));
    // The reading is older than the reset.
    let later = AccountFacts {
        now_ms: NOW + 2 * HOUR,
        ..facts("codex", Some(&usage))
    };
    assert_eq!(evaluate(&CooldownBook::default(), &later).status, S::Open);
    // The engine's own word wins over a full percentage.
    usage.windows[0].exhausted = Some(false);
    assert_eq!(
        evaluate(&CooldownBook::default(), &facts("codex", Some(&usage))).status,
        S::Open
    );
}

#[test]
fn paused_and_signed_out_accounts_are_closed() {
    let book = CooldownBook::default();
    let paused = evaluate(
        &book,
        &AccountFacts {
            paused: true,
            ..facts("codex", None)
        },
    );
    assert_eq!(
        (paused.status, paused.closed_reason),
        (S::Closed, Some(R::Paused))
    );
    let out = evaluate(
        &book,
        &AccountFacts {
            signed_out: true,
            paused: true,
            ..facts("codex", None)
        },
    );
    assert_eq!(
        (out.status, out.closed_reason),
        (S::Closed, Some(R::SignedOut))
    );
    assert!(!worth_showing(&evaluate(&book, &facts("codex", None))));
}

fn candidate(id: &str, closed: Option<R>, api_key: bool) -> AccountCandidate {
    let mut health = evaluate(&CooldownBook::default(), &facts("codex", None));
    if let Some(reason) = closed {
        health.status = S::Closed;
        health.closed_reason = Some(reason);
    }
    AccountCandidate {
        instance_id: id.to_owned(),
        health,
        api_key,
    }
}

#[test]
fn the_default_is_kept_while_open_and_closed_accounts_are_passed_over_in_order() {
    let order = ["c".to_owned(), "b".to_owned()];
    let open = [
        candidate("a", None, true),
        candidate("b", None, false),
        candidate("c", None, false),
    ];
    let got = choose("a", &order, &open, true, |_| true);
    assert_eq!(
        got.chosen_instance_id.as_deref(),
        Some("a"),
        "a chosen default may be an API key account"
    );
    assert_eq!((got.skipped.len(), got.diagnostic), (0, None));
    let mixed = [
        candidate("a", Some(R::QuotaExhausted), false),
        candidate("b", None, false),
        candidate("c", Some(R::Paused), false),
    ];
    let got = choose("a", &order, &mixed, true, |_| true);
    assert_eq!(got.chosen_instance_id.as_deref(), Some("b"));
    assert_eq!(
        got.skipped,
        [
            ("a".to_owned(), R::QuotaExhausted),
            ("c".to_owned(), R::Paused)
        ]
    );
    assert!(got.diagnostic.is_some());
}

#[test]
fn an_api_key_account_stands_in_only_when_allowed() {
    let list = [
        candidate("a", Some(R::RateLimited), false),
        candidate("b", None, true),
    ];
    let got = choose("a", &[], &list, true, |_| true);
    assert_eq!(got.chosen_instance_id, None);
    assert!(got.diagnostic.unwrap().contains("API key"));
    let got = choose("a", &[], &list, false, |_| true);
    assert_eq!(got.chosen_instance_id.as_deref(), Some("b"));
}

#[test]
fn a_second_entry_of_a_closed_account_is_no_way_around_it() {
    let mut twin = candidate("b", None, false);
    twin.health.duplicate_of_instance_id = Some("a".into());
    let list = [candidate("a", Some(R::QuotaExhausted), false), twin];
    let got = choose("a", &[], &list, true, |_| true);
    assert_eq!(got.chosen_instance_id, None);
    assert_eq!(got.skipped[1], ("b".to_owned(), R::DuplicateLogin));
}

#[test]
fn a_walk_offers_each_account_once_and_ends() {
    let mut cuts = WalkCuts::default();
    let list = [candidate("a", None, false), candidate("b", None, false)];
    let mut next = |cut: &str| choose("a", &[], &list, true, |id| cuts.visit(cut, id));
    assert_eq!(next("w1").chosen_instance_id.as_deref(), Some("a"));
    assert_eq!(next("w1").chosen_instance_id.as_deref(), Some("b"));
    let end = next("w1");
    assert_eq!(end.chosen_instance_id, None);
    assert!(end.diagnostic.unwrap().contains("2 already tried"));
    assert_eq!(
        next("w2").chosen_instance_id.as_deref(),
        Some("a"),
        "another search starts fresh"
    );
    cuts.end("w1");
    assert!(cuts.visit("w1", "a"));
    for n in 0..1000 {
        cuts.visit(&format!("many{n}"), "a");
    }
    assert!(cuts.visited.len() <= WalkCuts::MAX && cuts.order.len() <= WalkCuts::MAX);
}

#[test]
fn accounts_are_the_same_by_email_and_workspace_only() {
    let auth = |email: Option<&str>, workspace: Option<&str>| -> ServerProviderAuth {
        serde_json::from_value(json!({"status": "authenticated"}))
            .map(|mut a: ServerProviderAuth| {
                a.email = email.map(str::to_owned);
                a.workspace_id = workspace.map(str::to_owned);
                a
            })
            .unwrap()
    };
    let one = auth(Some("Me@Example.com "), Some("w1"));
    assert!(same_account(
        "codex",
        &one,
        &auth(Some("me@example.com"), Some("w1"))
    ));
    assert!(!same_account(
        "codex",
        &one,
        &auth(Some("me@example.com"), Some("w2"))
    ));
    assert!(!same_account("codex", &auth(None, None), &auth(None, None)));
    let mut custom = one.clone();
    custom.endpoint = Some("http://127.0.0.1:1".into());
    assert!(!same_account("codex", &one, &custom));
}

#[test]
fn a_reading_with_plan_usage_left_ends_a_used_up_quota_but_not_a_request_pause() {
    let mut book = CooldownBook::default();
    let of = |book: &CooldownBook| evaluate(book, &facts("codex", None)).closed_reason;
    let read = |text| classify("codex", None, &signal(None, text), NOW).unwrap();
    book.record(
        "codex",
        "codex",
        read("usageLimitExceeded retry after 3h"),
        NOW,
    );
    assert!(book.limits_cleared("codex"), "an earned reset was redeemed");
    assert_eq!(of(&book), None);
    // Percentages say nothing about how fast requests may come.
    book.record("codex", "codex", read("rateLimitExceeded"), NOW);
    assert!(!book.limits_cleared("codex"));
    assert_eq!(of(&book), Some(R::RateLimited));
}
