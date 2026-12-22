use super::{
    AppLinkScheme, BlockedLinkReason, ColdStartLinkBuffer, DeepLinkError, DeepLinkPrompt,
    DeepLinkTarget, DispatchOutcome, MAX_DEEP_LINK_URL_BYTES, MAX_THREAD_PROMPT_LINK_URL_BYTES,
    PendingNavigationSource, RefusedPromptReason, parse_deep_link,
};

#[test]
fn parses_all_allowed_schemes_and_core_targets() {
    let thread = parse_deep_link("goat2://threads/env-1/thr-9?message=msg-42").expect("thread");
    assert_eq!(thread.scheme, AppLinkScheme::Goat2);
    assert_eq!(
        thread.target,
        DeepLinkTarget::Thread {
            environment_id: "env-1".into(),
            thread_id: "thr-9".into(),
            message_id: Some("msg-42".into()),
        }
    );

    let bot = parse_deep_link("goat2-native://bots/env-1/bot-main/task-7").expect("bot");
    assert_eq!(bot.scheme, AppLinkScheme::Goat2Native);
    assert_eq!(
        bot.target,
        DeepLinkTarget::Bot {
            environment_id: Some("env-1".into()),
            bot_id: Some("bot-main".into()),
            task_id: Some("task-7".into()),
        }
    );

    let inbox = parse_deep_link("goat2-native-dev://inbox?env=env-1&filter=unread").expect("inbox");
    assert_eq!(inbox.scheme, AppLinkScheme::Goat2NativeDev);
    assert_eq!(
        inbox.target,
        DeepLinkTarget::Inbox {
            environment_id: Some("env-1".into()),
            filter: Some("unread".into()),
        }
    );

    let pairing =
        parse_deep_link("goat2://pair?pen=pen1:INVITE_CODE_ABC&relay=wss://relay.trygoat.ai")
            .expect("pairing");
    assert_eq!(
        pairing.target,
        DeepLinkTarget::Pairing {
            invite_code: Some("pen1:INVITE_CODE_ABC".into()),
            relay_hint: Some("wss://relay.trygoat.ai".into()),
        }
    );

    let approval = parse_deep_link("https://app.trygoat.ai/decisions/env-1/req-55?thread=thr-2")
        .expect("approval");
    assert_eq!(approval.scheme, AppLinkScheme::HttpsUniversal);
    assert_eq!(
        approval.target,
        DeepLinkTarget::Approval {
            environment_id: "env-1".into(),
            request_id: "req-55".into(),
            thread_id: Some("thr-2".into()),
        }
    );

    let pr =
        parse_deep_link("https://goat.si/prs/env-1/goat-si/goat/6421?host=github.com").expect("pr");
    assert_eq!(pr.scheme, AppLinkScheme::HttpsUniversal);
    assert_eq!(
        pr.target,
        DeepLinkTarget::PullRequest {
            environment_id: "env-1".into(),
            repository: "goat-si/goat".into(),
            number: 6421,
            host: Some("github.com".into()),
        }
    );

    let settings = parse_deep_link("goat2-native://settings/notifications").expect("settings");
    assert_eq!(
        settings.target,
        DeepLinkTarget::Settings {
            section: Some("notifications".into()),
        }
    );
}

#[test]
fn rejects_external_approval_quishing_links_even_encoded() {
    for url in [
        "goat2-approve:mesh/v1?c=abc&p=def",
        "goat2://approve?code=123",
        "goat2-native://approve/request-1",
        "goat2-native-dev://mesh-join/token",
        "goat2://web-login?session=xyz",
        "goat2://exp-host/--/approve/bypass",
        "https://app.trygoat.ai/approve?token=secret",
        "https://app.trygoat.ai/mesh-join/abc",
        "https://goat.si/web-login",
        "goat2://%61pprove/bypass",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::ExternalApprovalForbidden,
                    ..
                }
            ),
            "expected ExternalApprovalForbidden for {url}, got {err:?}"
        );
        assert!(
            !err.to_string().contains("secret") && !err.to_string().contains("xyz"),
            "error leaked query secret for {url}: {err}"
        );
    }
}

#[test]
fn rejects_dangerous_and_unsupported_schemes() {
    for url in [
        "javascript:alert(1)",
        "JAVASCRIPT://alert(1)",
        "data:text/html,<script>alert(1)</script>",
        "vbscript:msgbox(1)",
        "file:///etc/passwd",
        "blob:https://app.trygoat.ai/123",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::DangerousScheme,
                    ..
                }
            ),
            "expected DangerousScheme for {url}, got {err:?}"
        );
    }

    for url in [
        "http://app.trygoat.ai/threads/env-1/thr-1",
        "ftp://app.trygoat.ai/threads/env-1/thr-1",
        "evilapp://threads/env-1/thr-1",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UnsupportedScheme,
                    ..
                }
            ),
            "expected UnsupportedScheme for {url}, got {err:?}"
        );
    }
}

#[test]
fn rejects_crlf_control_chars_path_traversal_and_untrusted_hosts() {
    for url in [
        "goat2://threads/env-1/thr-1\r\nX-Injected: 1",
        "goat2://threads/env-1/thr-1\n",
        "goat2://threads/env-1/thr%0d%0a1",
        "goat2://threads/env-1/thr%001",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UnsafeCharacters,
                    ..
                }
            ),
            "expected UnsafeCharacters for {url:?}, got {err:?}"
        );
    }

    for url in [
        "goat2://threads/../settings/privacy",
        "goat2://threads/env-1/%2e%2e/thr-1",
        "goat2://threads/env-1/a%2fb",
        "goat2://threads/env-1/a\\b",
        "https://app.trygoat.ai/threads/env-1/%5cetc",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::PathTraversal,
                    ..
                }
            ),
            "expected PathTraversal for {url:?}, got {err:?}"
        );
    }

    for url in [
        "https://app.trygoat.ai.evil.com/threads/env-1/thr-1",
        "https://evil.example/threads/env-1/thr-1",
        "https://app.trygoat.ai:8443/threads/env-1/thr-1",
    ] {
        let err = parse_deep_link(url).expect_err(url);
        assert!(
            matches!(
                err,
                DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UntrustedHost,
                    ..
                }
            ),
            "expected UntrustedHost for {url:?}, got {err:?}"
        );
    }

    let userinfo_err = parse_deep_link("https://user:pass@app.trygoat.ai/threads/env-1/thr-1")
        .expect_err("userinfo");
    assert!(matches!(
        userinfo_err,
        DeepLinkError::Blocked {
            reason: BlockedLinkReason::MalformedTarget,
            ..
        }
    ));

    let oversized = format!(
        "goat2://threads/env-1/{}",
        "a".repeat(MAX_DEEP_LINK_URL_BYTES)
    );
    assert!(matches!(
        parse_deep_link(&oversized),
        Err(DeepLinkError::Malformed { .. })
    ));

    // Reject dangerous relay scheme, double-encoded escapes, and Unicode C1 controls.
    assert!(matches!(
        parse_deep_link("goat2://pair?pen=abc&relay=javascript:alert(1)"),
        Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::DangerousScheme,
            ..
        })
    ));
    for encoded_bypass in [
        "goat2://threads/env-1/thr-1?message=..",
        "goat2://threads/env-1/%252e%252e",
        "goat2://threads/env-1/a%252fb",
        "goat2://threads/env-1/thr-1?message=%2500",
    ] {
        assert!(
            matches!(
                parse_deep_link(encoded_bypass),
                Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::PathTraversal,
                    ..
                })
            ),
            "expected PathTraversal for {encoded_bypass}"
        );
    }
    assert!(matches!(
        parse_deep_link("goat2://threads/env-1/a%C2%85b"),
        Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::UnsafeCharacters,
            ..
        })
    ));
}

#[test]
fn cold_start_buffer_holds_links_and_push_taps_until_mark_ready() {
    let mut buffer = ColdStartLinkBuffer::with_capacity(3);
    assert!(!buffer.is_ready());
    assert_eq!(buffer.pending_count(), 0);

    let r1 = buffer
        .submit_url("goat2-native://threads/env-1/thr-1", 100)
        .expect("submit 1");
    assert_eq!(r1, DispatchOutcome::Buffered { pending_count: 1 });

    // Consecutive identical link is deduplicated while buffered.
    let dup = buffer
        .submit_url("goat2-native://threads/env-1/thr-1", 101)
        .expect("dup");
    assert_eq!(dup, DispatchOutcome::Deduplicated { pending_count: 1 });

    // Push tap buffers alongside deep links and validates target invariants.
    let tap = buffer
        .submit_push_tap(
            DeepLinkTarget::Approval {
                environment_id: "env-1".into(),
                request_id: "req-9".into(),
                thread_id: Some("thr-1".into()),
            },
            102,
        )
        .expect("valid push tap");
    assert_eq!(tap, DispatchOutcome::Buffered { pending_count: 2 });

    // Unsafe foreign-constructed push tap is rejected without mutating the buffer.
    assert!(matches!(
        buffer.submit_push_tap(
            DeepLinkTarget::Pairing {
                invite_code: Some("abc".into()),
                relay_hint: Some("javascript:CANARY".into()),
            },
            102,
        ),
        Err(DeepLinkError::Blocked {
            reason: BlockedLinkReason::DangerousScheme,
            ..
        })
    ));
    assert_eq!(buffer.pending_count(), 2);

    // Invalid link is rejected without corrupting buffer.
    assert!(buffer.submit_url("javascript:alert(1)", 103).is_err());
    assert_eq!(buffer.pending_count(), 2);

    // Overflow drops oldest deterministically.
    buffer.submit_url("goat2://inbox", 104).expect("submit 3");
    buffer
        .submit_url("goat2://settings/privacy", 105)
        .expect("submit 4");
    assert_eq!(buffer.pending_count(), 3);
    assert_eq!(buffer.dropped_count(), 1);

    let drained = buffer.mark_ready();
    assert!(buffer.is_ready());
    assert_eq!(buffer.pending_count(), 0);
    assert_eq!(drained.len(), 3);
    assert_eq!(drained[0].source, PendingNavigationSource::PushTap);
    assert_eq!(
        drained[1].target,
        DeepLinkTarget::Inbox {
            environment_id: None,
            filter: None
        }
    );
    assert_eq!(
        drained[2].target,
        DeepLinkTarget::Settings {
            section: Some("privacy".into()),
        }
    );

    // Once ready, links dispatch immediately without buffering.
    let warm = buffer
        .submit_url("goat2://threads/env-2/thr-8", 200)
        .expect("warm");
    assert!(matches!(
        warm,
        DispatchOutcome::Immediate { navigation }
            if navigation.target == DeepLinkTarget::Thread {
                environment_id: "env-2".into(),
                thread_id: "thr-8".into(),
                message_id: None,
            }
    ));
    assert_eq!(buffer.pending_count(), 0);
}

#[test]
fn dev_and_preview_schemes_route_and_keep_the_approval_block() {
    let thread = DeepLinkTarget::Thread {
        environment_id: "env-1".into(),
        thread_id: "thr-9".into(),
        message_id: None,
    };
    for url in [
        "goat2-dev://threads/env-1/thr-9",
        "goat2-preview://threads/env-1/thr-9",
        "GOAT2-DEV://threads/env-1/thr-9",
    ] {
        assert_eq!(parse_deep_link(url).expect(url).target, thread, "{url}");
    }
    for url in [
        "goat2-dev://approve?c=abc",
        "goat2-preview://approve/web",
        "goat2-dev://mesh-join/v1",
        "goat2-preview://web-login?s=abc",
        "goat2-dev://expo-host/--/approve",
    ] {
        assert!(
            matches!(
                parse_deep_link(url),
                Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::ExternalApprovalForbidden,
                    ..
                })
            ),
            "{url}"
        );
    }
}

#[test]
fn nightly_and_www_universal_hosts_are_allowlisted_exactly() {
    for host in [
        "nightly.app.trygoat.ai",
        "www.goat.si",
        "NIGHTLY.app.trygoat.ai",
    ] {
        let url = format!("https://{host}/threads/env-1/thr-9");
        assert!(parse_deep_link(&url).is_ok(), "{url}");
    }
    for host in [
        "evil.app.trygoat.ai",
        "wwwgoat.si",
        "www.goat.si.evil.example",
        "nightly.goat.si",
    ] {
        let url = format!("https://{host}/threads/env-1/thr-9");
        assert!(
            matches!(
                parse_deep_link(&url),
                Err(DeepLinkError::Blocked {
                    reason: BlockedLinkReason::UntrustedHost,
                    ..
                })
            ),
            "{url}"
        );
    }
}

#[test]
fn https_pen_links_open_pairing_on_goat_hosts_only() {
    let pairing = DeepLinkTarget::Pairing {
        invite_code: Some("AbC_d-123".into()),
        relay_hint: None,
    };
    for url in [
        "https://goat.si/pair?pen=AbC_d-123",
        "https://goat.si/mobile/pair?pen=AbC_d-123",
        "https://app.goat.si/pair/?pen=AbC_d-123",
        "https://goat2.app/pair?pen=AbC_d-123",
        "https://pair.goat.si/pair?pen=AbC_d-123",
        "https://pair.goat.si/?pen=AbC_d-123",
        "https://pair.goat.si?pen=AbC_d-123",
    ] {
        assert_eq!(parse_deep_link(url).expect(url).target, pairing, "{url}");
    }

    for (url, expected) in [
        // Pairing-only hosts open nothing but a Pen link.
        (
            "https://pair.goat.si/threads/env-1/thr-9",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://goat2.app/settings",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://goat2.app/?pen=AbC_d-123",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://pair.goat.si/approve?pen=AbC_d-123",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://evilpair.goat.si/pair?pen=AbC_d-123",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://pair.goat.si.evil.example/pair?pen=AbC_d-123",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "https://pair.goat.si:8443/pair?pen=AbC_d-123",
            BlockedLinkReason::UntrustedHost,
        ),
        (
            "http://pair.goat.si/pair?pen=AbC_d-123",
            BlockedLinkReason::UnsupportedScheme,
        ),
        (
            "https://goat.si/pair?pen=not%20base64url",
            BlockedLinkReason::MalformedTarget,
        ),
        (
            "https://goat.si/pair?pen=AbC&pen=dEf",
            BlockedLinkReason::MalformedTarget,
        ),
        (
            "https://pair.goat.si/pair",
            BlockedLinkReason::MalformedTarget,
        ),
        (
            "https://pair.goat.si/pair?pen=",
            BlockedLinkReason::MalformedTarget,
        ),
    ] {
        match parse_deep_link(url) {
            Err(DeepLinkError::Blocked { reason, detail }) => {
                assert_eq!(reason, expected, "{url}");
                assert!(!detail.contains("AbC"), "error leaked the invite for {url}");
            }
            other => panic!("expected {expected:?} for {url}, got {other:?}"),
        }
    }
}

#[test]
fn thread_link_with_a_multiline_or_long_prompt_still_opens_the_thread() {
    let long_prompt = "%ED%95%9C".repeat(8_000);
    for query in [
        "prompt=line%201%0Aline%202",
        "prompt=C%3A%5Ctmp%0D%0Anext",
        &format!("prompt={long_prompt}"),
    ] {
        let parsed = parse_deep_link(&format!("goat2://threads/env-1/thr-9?message=m-1&{query}"))
            .unwrap_or_else(|e| panic!("{e:?} for a {} byte query", query.len()));
        assert_eq!(
            parsed.target,
            DeepLinkTarget::Thread {
                environment_id: "env-1".into(),
                thread_id: "thr-9".into(),
                message_id: Some("m-1".into()),
            }
        );
    }
}

fn thread_prompt(query: &str) -> Option<DeepLinkPrompt> {
    let url = format!("goat2://threads/env-1/thr-9?{query}");
    let parsed = parse_deep_link(&url).unwrap_or_else(|e| panic!("{url}: {e:?}"));
    assert!(matches!(parsed.target, DeepLinkTarget::Thread { .. }));
    parsed.prompt
}

fn prompt_text(text: &str, hidden_characters: u32) -> Option<DeepLinkPrompt> {
    Some(DeepLinkPrompt::Text {
        text: text.into(),
        hidden_characters,
    })
}

#[test]
fn thread_prompt_is_decoded_like_url_search_params() {
    for (query, expected) in [
        (
            "prompt=Fix+the%20build%2B1",
            prompt_text("Fix the build+1", 0),
        ),
        (
            "message=m-1&prompt=a%0D%0Ab%0Dc%5Cd",
            prompt_text("a\nb\nc\\d", 0),
        ),
        ("%70rompt=encoded+key", prompt_text("encoded key", 0)),
        ("prompt=first&prompt=second", prompt_text("first", 0)),
        (
            "prompt=100%25+%2F..%2F+%252e",
            prompt_text("100% /../ %2e", 0),
        ),
        ("prompt=%ED%95%9C%EA%B8%80#frag", prompt_text("한글", 0)),
        ("Prompt=case", None),
        ("prompt=", None),
        ("prompt=%20%0A%20", None),
        ("prompt", None),
        ("message=m-1", None),
    ] {
        assert_eq!(thread_prompt(query), expected, "{query}");
    }

    let web = parse_deep_link("https://nightly.app.trygoat.ai/threads/env-1/thr-9?prompt=hi")
        .expect("universal link");
    assert_eq!(web.scheme, AppLinkScheme::HttpsUniversal);
    assert_eq!(web.prompt, prompt_text("hi", 0));
}

#[test]
fn thread_prompt_drops_hidden_characters_and_reports_refusals() {
    let encode = |text: &str| {
        let encoded: String = text.bytes().map(|b| format!("%{b:02X}")).collect();
        format!("prompt={encoded}")
    };
    assert_eq!(
        thread_prompt(&encode(
            "a\u{200B}b\u{202E}c\u{FEFF}rate me\u{E0041}\u{E0042}"
        )),
        prompt_text("abcrate me", 5)
    );
    assert_eq!(
        thread_prompt(&encode("a\u{2028}b\u{2029}c\u{0}\u{85}")),
        prompt_text("a\nb\nc", 2)
    );
    let family = "\u{1F468}\u{200D}\u{1F469}\u{200D}\u{1F467} \u{2764}\u{FE0F}";
    assert_eq!(thread_prompt(&encode(family)), prompt_text(family, 0));
    assert_eq!(thread_prompt(&encode("a\u{200D}b")), prompt_text("ab", 1));
    assert_eq!(
        thread_prompt(&encode("\u{1F468}\u{200D}")),
        prompt_text("\u{1F468}", 1)
    );
    assert_eq!(
        thread_prompt("prompt=%E2%80%8B"),
        Some(DeepLinkPrompt::Refused {
            reason: RefusedPromptReason::OnlyHiddenCharacters
        })
    );

    // The limit counts UTF-16 units: an emoji is two.
    assert_eq!(
        thread_prompt(&encode(&"\u{1F468}".repeat(4_000))),
        prompt_text(&"\u{1F468}".repeat(4_000), 0)
    );
    assert_eq!(
        thread_prompt(&format!("prompt={}", "x".repeat(8_001))),
        Some(DeepLinkPrompt::Refused {
            reason: RefusedPromptReason::TooLong
        })
    );
}

#[test]
fn a_prompt_never_loosens_the_checks_on_the_rest_of_the_link() {
    let blocked = |url: &str, expected: BlockedLinkReason| match parse_deep_link(url) {
        Err(DeepLinkError::Blocked { reason, .. }) => assert_eq!(reason, expected, "{url}"),
        other => panic!("expected {expected:?} for {url}, got {other:?}"),
    };
    blocked(
        "goat2://threads/env-1/thr-9?message=%0A&prompt=hi",
        BlockedLinkReason::UnsafeCharacters,
    );
    blocked(
        "goat2://threads/env-1/..?prompt=hi",
        BlockedLinkReason::PathTraversal,
    );
    blocked(
        "goat2://threads/env-1/thr-9?prompt=raw\nnewline",
        BlockedLinkReason::UnsafeCharacters,
    );
    blocked(
        "goat2://approve/x?prompt=hi",
        BlockedLinkReason::ExternalApprovalForbidden,
    );
    blocked(
        "https://evil.example/threads/env-1/thr-9?prompt=hi",
        BlockedLinkReason::UntrustedHost,
    );
    // Only a thread link carries a prompt; elsewhere it gets no exception and no field.
    blocked(
        "goat2://inbox?prompt=a%0Ab",
        BlockedLinkReason::UnsafeCharacters,
    );
    blocked(
        "goat2://threads/env-1/thr-9/approvals/req-1?prompt=a%0Ab",
        BlockedLinkReason::UnsafeCharacters,
    );
    assert_eq!(
        parse_deep_link("goat2://inbox?prompt=hi")
            .expect("inbox")
            .prompt,
        None
    );

    let filler = "a".repeat(MAX_DEEP_LINK_URL_BYTES);
    for url in [
        format!("goat2://threads/env-1/thr-9?x={filler}&prompt=hi"),
        format!("goat2://inbox?prompt={filler}"),
        format!(
            "goat2://threads/env-1/thr-9?prompt={}",
            "a".repeat(MAX_THREAD_PROMPT_LINK_URL_BYTES)
        ),
    ] {
        assert!(
            matches!(parse_deep_link(&url), Err(DeepLinkError::Malformed { .. })),
            "{} bytes",
            url.len()
        );
    }
}

#[test]
fn dev_and_preview_schemes_are_reported_and_serialized() {
    for (url, scheme, name) in [
        ("goat2-dev://inbox", AppLinkScheme::Goat2Dev, "goat2_dev"),
        (
            "goat2-preview://inbox",
            AppLinkScheme::Goat2Preview,
            "goat2_preview",
        ),
    ] {
        let parsed = parse_deep_link(url).expect(url);
        assert_eq!(parsed.scheme, scheme);
        let json = serde_json::to_value(&parsed).expect("json");
        assert_eq!(json["scheme"], name);
        assert!(json.get("prompt").is_none(), "absent prompt is not written");
        assert_eq!(
            serde_json::from_value::<super::ParsedDeepLink>(json).expect("round trip"),
            parsed
        );
    }
}

#[test]
fn cold_start_buffer_keeps_each_prompt() {
    let mut buffer = ColdStartLinkBuffer::new();
    let link = |prompt: &str| format!("goat2-dev://threads/env-1/thr-1?prompt={prompt}");
    for (url, expected) in [
        (link("one"), DispatchOutcome::Buffered { pending_count: 1 }),
        (
            link("one"),
            DispatchOutcome::Deduplicated { pending_count: 1 },
        ),
        (link("two"), DispatchOutcome::Buffered { pending_count: 2 }),
    ] {
        assert_eq!(buffer.submit_url(&url, 1).expect(&url), expected);
    }
    let prompts: Vec<_> = buffer.mark_ready().into_iter().map(|n| n.prompt).collect();
    assert_eq!(prompts, [prompt_text("one", 0), prompt_text("two", 0)]);
}
