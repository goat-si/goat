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
            "grok",
            Some(429),
            "RateLimitError",
            Some((R::RateLimited, false)),
        ),
        (
            "grok",
            None,
            "ACCESS_REFUSED",
            Some((R::NeedsReauth, terminal)),
        ),
        ("grok", Some(401), "", Some((R::NeedsReauth, terminal))),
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
    // A later turn that completes, or a day, lets it be tried again. One that started before proves nothing.
    let later = AccountFacts {
        now_ms: NOW + QUARANTINE_RECHECK_MS,
        ..facts("codex", None)
    };
    assert_eq!(evaluate(&book, &later).status, S::Open);
    assert!(!book.worked("codex", None, NOW - 1));
    assert_eq!(evaluate(&book, &facts("codex", None)), health);
    assert!(book.worked("codex", None, NOW + 1));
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
}

#[test]
fn a_short_stated_wait_never_shortens_a_long_limit() {
    let mut book = CooldownBook::default();
    let until = |book: &CooldownBook| evaluate(book, &facts("codex", None)).cooldown_until;
    let read = |text: &str| classify("codex", None, &signal(Some(429), text), NOW).unwrap();
    let long = Some(goat2_engine_api::rfc3339_ms(NOW + 5 * 24 * HOUR));
    book.record(
        "codex",
        "codex",
        read("usageLimitExceeded, retry after 5d"),
        NOW,
    );
    assert!(!book.record("codex", "codex", read("retry after 2s"), NOW + 10));
    assert_eq!(until(&book), long);
    // The account refused again at NOW + 10: a turn that started before that proves nothing.
    assert!(!book.worked("codex", None, NOW + 5));
    assert_eq!(until(&book), long);
    assert!(book.worked("codex", None, NOW + 11));
    assert_eq!(until(&book), None);
}

#[test]
fn only_a_turn_that_started_after_a_stated_limit_ends_it() {
    let mut book = CooldownBook::default();
    let limit = signal(Some(429), "retry after 6d");
    let limit = classify("claudeAgent", None, &limit, NOW).unwrap();
    book.record("claudeAgent", "claudeAgent", limit, NOW);
    assert!(!book.worked("claudeAgent", None, NOW - 1));
    assert!(book.worked("claudeAgent", None, NOW + 1));
    let open = evaluate(&book, &facts("claudeAgent", None));
    assert_eq!(open.status, S::Open);
}

fn claude_usage(at: i64, windows: &[(&str, f64)]) -> ProviderUsageSnapshot {
    let windows: Vec<_> = windows
        .iter()
        .map(|(id, used)| {
            json!({"id": id, "kind": if *id == "five_hour" { "session" } else { "weekly" }, "label": id,
                "usedPercent": used, "resetsAt": goat2_engine_api::rfc3339_ms(NOW + 100 * HOUR)})
        })
        .collect();
    serde_json::from_value(json!({
        "providerInstanceId": "claudeAgent", "checkedAt": goat2_engine_api::rfc3339_ms(at),
        "windows": windows,
    }))
    .unwrap()
}

#[test]
fn a_newer_claude_reading_ends_only_the_limits_it_shows_free() {
    let with = |bucket: Option<&str>| {
        let mut book = CooldownBook::default();
        let signal = signal(None, "usage limit reached, retry after 6d").with_bucket(bucket);
        let verdict = classify("claudeAgent", None, &signal, NOW).unwrap();
        book.record("claudeAgent", "claudeAgent", verdict, NOW);
        book
    };
    let ends = |bucket, at, windows: &[(&str, f64)]| {
        with(bucket).note_reading("claudeAgent", &claude_usage(at, windows), NOW + 2)
    };
    let free = [
        ("five_hour", 12.0),
        ("seven_day", 30.0),
        ("seven_day_opus", 100.0),
    ];
    assert!(ends(None, NOW + 1, &free));
    assert!(ends(Some("five_hour"), NOW + 1, &free));
    assert!(
        !ends(Some("five_hour"), NOW - 1, &free),
        "read before the limit"
    );
    assert!(
        !ends(Some("five_hour"), NOW + 1, &free[1..]),
        "not in the reading"
    );
    assert!(!ends(Some("seven_day_opus"), NOW + 1, &free));
    assert!(!ends(
        None,
        NOW + 1,
        &[("five_hour", 100.0), ("seven_day", 30.0)]
    ));
}

#[test]
fn an_account_key_learned_after_the_cooldown_is_written() {
    let mut book = CooldownBook::default();
    let quiet = book.revision();
    book.note_account("codex", "acct1_a");
    assert_eq!(
        book.revision(),
        quiet,
        "nothing to write without a cooldown"
    );
    let mut book = CooldownBook::default();
    let limit = classify("codex", None, &signal(None, "usageLimitExceeded"), NOW).unwrap();
    book.record("codex", "codex", limit, NOW);
    let saved = book.revision();
    book.note_account("codex", "acct1_a");
    assert_ne!(book.revision(), saved);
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
        evaluate(&CooldownBook::default(), &facts("grok", Some(&usage))).status,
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
        being_checked: false,
        offers_model: true,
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
    let got = choose("a", &order, &open, true, true, |_| true);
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
    let got = choose("a", &order, &mixed, true, true, |_| true);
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
    let got = choose("a", &[], &list, true, true, |_| true);
    assert_eq!(got.chosen_instance_id, None);
    assert!(got.diagnostic.unwrap().contains("API key"));
    let got = choose("a", &[], &list, false, true, |_| true);
    assert_eq!(got.chosen_instance_id.as_deref(), Some("b"));
}

#[test]
fn a_second_entry_of_a_closed_account_is_no_way_around_it() {
    let mut twin = candidate("b", None, false);
    twin.health.duplicate_of_instance_id = Some("a".into());
    let list = [candidate("a", Some(R::QuotaExhausted), false), twin];
    let got = choose("a", &[], &list, true, true, |_| true);
    assert_eq!(got.chosen_instance_id, None);
    assert_eq!(got.skipped[1], ("b".to_owned(), R::DuplicateLogin));
}

#[test]
fn a_walk_offers_each_account_once_and_ends() {
    let mut cuts = WalkCuts::default();
    let list = [candidate("a", None, false), candidate("b", None, false)];
    let mut next = |cut: &str| choose("a", &[], &list, true, true, |id| cuts.visit(cut, id));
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
    let same = |driver: &str, a: &ServerProviderAuth, b: &ServerProviderAuth| {
        let sign_in = |auth| SignIn {
            auth,
            account_id: None,
        };
        same_account(driver, sign_in(a), sign_in(b))
    };
    let one = auth(Some("Me@Example.com "), Some("w1"));
    for driver in ["claudeAgent", "codex"] {
        assert!(same(
            driver,
            &one,
            &auth(Some("me@example.com"), Some("w1"))
        ));
        assert!(!same(
            driver,
            &one,
            &auth(Some("me@example.com"), Some("w2"))
        ));
        assert!(!same(driver, &auth(None, None), &auth(None, None)));
        let mut custom = one.clone();
        custom.endpoint = Some("http://127.0.0.1:1".into());
        assert!(!same(driver, &one, &custom));
    }
}

const KYC02: &str = "bitkyc02@gmail.com";
const KYC09: &str = "bitkyc09@gmail.com";

fn auth_of(value: serde_json::Value) -> ServerProviderAuth {
    serde_json::from_value(value).unwrap()
}

fn matched(id: &str) -> AccountMatchOutcome {
    AccountMatchOutcome::Matched {
        instance_id: id.into(),
    }
}

#[test]
fn accounts_that_look_alike_masked_are_told_apart_by_their_full_address() {
    let label = |email| {
        goat2_contracts::usage_account_identity(ANTIGRAVITY, Some(email), None)
            .unwrap()
            .label
    };
    assert_eq!(label(KYC02), label(KYC09), "people see one label for both");
    let auth = auth_of(json!({"status": "authenticated", "email": " BitKyc02@Gmail.com "}));
    let sign_in = SignIn {
        auth: &auth,
        account_id: None,
    };
    let compare = |email| {
        let expected = AccountExpectation::new(email, None).unwrap();
        match_account(ANTIGRAVITY, "antigravity-2", &expected, sign_in)
    };
    assert_eq!(compare(KYC02), matched("antigravity-2"));
    let other = AccountMatchOutcome::Mismatch {
        instance_id: Some("antigravity-2".into()),
    };
    assert_eq!(compare(KYC09), other);
    assert_eq!(other.refusal().unwrap().0, "account_mismatch");
}

#[test]
fn an_expectation_needs_a_full_address_and_shows_none() {
    for text in [
        "b\u{2022}\u{2022}\u{2022}@gmail.com",
        "b***@gmail.com",
        "bitkyc\u{2026}@gmail.com",
        "bitkyc02",
        "@gmail.com",
        "bitkyc02@",
        "bit kyc@gmail.com",
        "",
    ] {
        assert_eq!(AccountExpectation::new(text, None), None, "{text}");
    }
    let expected = AccountExpectation::new(KYC02, Some("acct-secret")).unwrap();
    let shown = format!("{expected:?}");
    assert!(
        !shown.contains("kyc") && !shown.contains("gmail") && !shown.contains("secret"),
        "{shown}"
    );
}

#[test]
fn an_entry_that_names_no_account_is_unconfirmed_and_never_another_one() {
    use UnconfirmedReason as U;
    let masked = "b\u{2022}\u{2022}\u{2022}@gmail.com";
    for (auth, why) in [
        (json!({"status": "unknown"}), U::NotChecked),
        (json!({"status": "unauthenticated"}), U::NotSignedIn),
        (json!({"status": "authenticated"}), U::NoAddress),
        (
            json!({"status": "authenticated", "type": "apiKey"}),
            U::NoAddress,
        ),
        (
            json!({"status": "authenticated", "email": masked}),
            U::NoAddress,
        ),
        (
            json!({"status": "authenticated", "email": KYC02, "endpoint": "http://127.0.0.1:1"}),
            U::CustomEndpoint,
        ),
    ] {
        let auth = auth_of(auth);
        let sign_in = SignIn {
            auth: &auth,
            account_id: None,
        };
        let expected = AccountExpectation::new(KYC02, None).unwrap();
        let outcome = match_account(ANTIGRAVITY, "antigravity-2", &expected, sign_in);
        let unconfirmed = AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: "antigravity-2".into(),
            reason: why,
        };
        assert_eq!(outcome, unconfirmed);
        let (code, text) = outcome.refusal().unwrap();
        assert_eq!(code, "identity_unconfirmed");
        assert!(
            text.contains("antigravity-2") && !text.contains('@'),
            "{text}"
        );
    }
}

#[test]
fn an_expected_account_id_has_to_be_read_and_equal() {
    let auth = auth_of(json!({"status": "authenticated", "email": KYC02}));
    let compare = |driver, wanted, read| {
        let expected = AccountExpectation::new(KYC02, Some(wanted)).unwrap();
        let sign_in = SignIn {
            auth: &auth,
            account_id: read,
        };
        match_account(driver, "work", &expected, sign_in)
    };
    assert_eq!(compare(CODEX, "team", Some(" team ")), matched("work"));
    let other = AccountMatchOutcome::Mismatch {
        instance_id: Some("work".into()),
    };
    assert_eq!(compare(CODEX, "team", Some("personal")), other);
    for (driver, read) in [(CODEX, None), (CLAUDE, Some("team"))] {
        let unconfirmed = AccountMatchOutcome::IdentityUnconfirmed {
            instance_id: "work".into(),
            reason: UnconfirmedReason::NoAccountId,
        };
        assert_eq!(compare(driver, "team", read), unconfirmed, "{driver}");
    }
}

#[test]
fn a_masked_address_is_nobodys_address() {
    let auth: ServerProviderAuth = serde_json::from_value(
        json!({"status": "authenticated", "email": "b\u{2022}\u{2022}\u{2022}@gmail.com"}),
    )
    .unwrap();
    let own = SignIn {
        auth: &auth,
        account_id: Some("acct"),
    };
    for driver in ["claudeAgent", "codex", "antigravity"] {
        assert!(!same_account(driver, own, own), "{driver}");
    }
}

/// One email, a personal account and a Team workspace: only the account id tells them apart.
#[test]
fn codex_accounts_of_one_email_are_the_same_only_by_account_id() {
    let auth: ServerProviderAuth =
        serde_json::from_value(json!({"status": "authenticated", "email": "me@example.com"}))
            .unwrap();
    let same = |driver, a, b| {
        let sign_in = |account_id| SignIn {
            auth: &auth,
            account_id,
        };
        same_account(driver, sign_in(a), sign_in(b))
    };
    assert!(!same("codex", Some("personal"), Some("team")));
    assert!(!same("codex", None, None), "not known yet");
    assert!(!same("codex", Some("personal"), None));
    assert!(same("codex", Some("team"), Some(" team ")));
    assert!(same("claudeAgent", None, None));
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
    let left = codex_usage(10.0, json!(null));
    assert!(
        book.note_reading("codex", &left, NOW),
        "an earned reset was redeemed"
    );
    assert_eq!(of(&book), None);
    // Percentages say nothing about how fast requests may come.
    book.record("codex", "codex", read("rateLimitExceeded"), NOW);
    assert!(!book.note_reading("codex", &left, NOW));
    assert_eq!(of(&book), Some(R::RateLimited));
}

/// Antigravity's bare 401 and 403 pass by themselves, whatever wait the text around them names; a stated
/// revocation closes the account at once, over a pause and for every model.
#[test]
fn an_antigravity_refusal_pauses_a_minute_and_a_revocation_closes_the_account() {
    for status in [401, 403] {
        for text in ["", "forbidden", "blocked, try again in 3 hours"] {
            let got = verdict("antigravity", Some("gemini-4-neon"), Some(status), text).unwrap();
            assert_eq!(
                (
                    got.reason,
                    got.terminal,
                    got.official_reset,
                    got.reset_at_ms
                ),
                (R::RateLimited, false, false, NOW + RATE_LIMIT_ESTIMATE_MS),
                "{status} {text:?}"
            );
        }
    }
    // A rate limit keeps the wait it states.
    let limited = verdict("antigravity", None, Some(429), "try again in 3 hours").unwrap();
    assert_eq!(limited.reset_at_ms, NOW + 3 * HOUR);

    let mut book = CooldownBook::default();
    let pause = verdict("antigravity", Some("gemini-4-neon"), Some(401), "").unwrap();
    book.record("antigravity", "antigravity", pause, NOW);
    let revoked = classify(
        "antigravity",
        Some("gemini-4-neon"),
        &AccountSignal::of(AccountErrorCode::CredentialsRevoked),
        NOW,
    )
    .unwrap();
    assert!(revoked.terminal);
    assert!(book.record("antigravity", "antigravity", revoked, NOW));
    for model in [None, Some("gemini-4-neon"), Some("claude-opus-5-6")] {
        let health = evaluate(
            &book,
            &AccountFacts {
                model,
                now_ms: NOW + HOUR,
                ..facts("antigravity", None)
            },
        );
        assert_eq!(health.status, S::Closed, "{model:?}");
        assert_eq!(health.closed_reason, Some(R::NeedsReauth), "{model:?}");
        assert!(!takes_work(&health), "{model:?}");
    }
}

/// Spent AI credits stop the models that needed them until a later look, and never the sign-in.
#[test]
fn spent_antigravity_credits_are_a_limit_and_not_a_closed_account() {
    let spent = classify(
        "antigravity",
        Some("claude-opus-5-6"),
        &AccountSignal::of(AccountErrorCode::CreditsDepleted),
        NOW,
    )
    .unwrap();
    assert_eq!(
        (spent.reason, spent.terminal, spent.bucket.as_str()),
        (R::QuotaExhausted, false, "3p")
    );
    assert_eq!(spent.reset_at_ms, NOW + QUOTA_ESTIMATE_MS);
}
