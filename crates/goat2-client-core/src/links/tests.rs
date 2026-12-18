use super::{
    AppLinkScheme, BlockedLinkReason, ColdStartLinkBuffer, DeepLinkError, DeepLinkTarget,
    DispatchOutcome, MAX_DEEP_LINK_URL_BYTES, PendingNavigationSource, parse_deep_link,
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
