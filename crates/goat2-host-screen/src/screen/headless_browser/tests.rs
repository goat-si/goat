//! Shared test helpers and the [FallbackTabPort] routing and affinity tests.

use super::*;
use crate::screen::relay::{fake::FakeDesktop, new_credential};
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenRelayUrl};
use std::fs;
use tempfile::TempDir;

pub(super) fn write_fake_browser_file(dir: &TempDir) -> PathBuf {
    let path = dir.path().join("fake-chromium");
    fs::write(&path, "fake-browser").expect("write fake browser");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).expect("chmod fake browser");
    }
    path
}

/// A scripted headless browser (scripted.rs) whose explicit browser is a runnable fake file in `dir`.
pub(super) fn scripted_browser(dir: &TempDir) -> Arc<HeadlessBrowser> {
    Arc::new(HeadlessBrowser::scripted(HeadlessBrowserConfig {
        executable_path: Some(write_fake_browser_file(dir)),
        chrome_headless_shell_dir: None,
    }))
}

pub(super) fn make_relay(serves: bool) -> Arc<TabRelay> {
    let relay = TabRelay::with_credential(new_credential());
    let relay = if serves { relay } else { relay.disabled() };
    relay.set_environment("env".to_owned());
    Arc::new(relay)
}

pub(super) fn soon() -> Instant {
    Instant::now() + Duration::from_secs(10)
}

pub(super) fn open_req(url: &str) -> ScreenTabRequest {
    ScreenTabRequest::Open {
        url: ScreenRelayUrl::new(url).unwrap(),
    }
}

pub(super) fn tab_ref(thread_key: &str, tab_id: &str, generation: u64) -> ScreenTabRef {
    ScreenTabRef {
        thread_id: ThreadId::new(thread_key),
        tab_id: ScreenRelayTabId::new(tab_id).unwrap(),
        generation,
    }
}

#[tokio::test]
async fn fallback_desktop_attached_wins_and_never_starts_the_headless_browser() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "desktop-tab", 1)),
            value: None,
            truncated: false,
            receipt: None,
        })
    });
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    assert!(port.desktop_ready());
    assert!(port.tabs_ready());
    assert_eq!(
        port.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    let sent = port
        .send(
            &ThreadId::new("t1"),
            open_req("https://example.com"),
            soon(),
        )
        .await;
    match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { tab_ref, .. }) => {
            assert_eq!(tab_ref.unwrap().tab_id.as_str(), "desktop-tab");
        }
        other => panic!("expected desktop Ok, got {other:?}"),
    }
    assert_eq!(desktop.requests().len(), 1);
    assert!(
        headless.scripted_calls() == 0,
        "headless must never start while desktop is attached"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn fallback_desktop_detached_routes_to_the_headless_browser_and_enabled_on_disabled_relay() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    // Linux default: desktop relay disabled (serves() == false).
    let relay = make_relay(false);
    assert!(!relay.serves());

    let port = FallbackTabPort::new(relay, Some(headless.clone()));
    assert!(
        port.enabled(),
        "enabled() must be true when headless is configured even if desktop relay is disabled"
    );
    assert!(!port.desktop_ready());
    assert!(port.headless_ready());
    assert!(port.tabs_ready());
    assert_eq!(
        port.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    let sent = port
        .send(
            &ThreadId::new("t1"),
            open_req("https://example.com"),
            soon(),
        )
        .await;
    match sent {
        TabSend::Answered(ScreenTabOutcome::Ok { tab_ref, value, .. }) => {
            let tab_ref = tab_ref.expect("tabRef from headless");
            assert_eq!(tab_ref.thread_id.as_str(), "env:t1");
            assert_eq!(tab_ref.tab_id.as_str(), "tab-1");
            assert_eq!(tab_ref.generation, 1);
            let val = value.expect("value from headless");
            assert_eq!(val.as_value()["url"], "https://example.com");
        }
        other => panic!("expected headless Ok, got {other:?}"),
    }
    port.shutdown().await;
}

#[tokio::test]
async fn fallback_cross_thread_tab_ref_refused_before_the_headless_browser() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(false);
    let port = FallbackTabPort::new(relay, Some(headless.clone()));

    let foreign_tab = tab_ref("env:other-thread", "tab-9", 1);
    let sent = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: foreign_tab,
                limits: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        sent,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::NotOwner,
            receipt: None,
            diagnostic: None,
        })
    ));
    assert!(
        headless.scripted_calls() == 0,
        "cross-thread refusal must happen before touching headless"
    );
    port.shutdown().await;
}

/// The headless headless never receives a secret fill: with the desktop detached, every fill is refused
/// `unsupported_op` before a secret value leaves the host, and the headless browser is not even started.
#[tokio::test]
async fn fallback_headless_backend_refuses_secret_fills_before_any_value_leaves_the_host() {
    use goat2_contracts::screen_relay::{ScreenRelaySecretValue, ScreenTabSecretFillKind};
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let port = FallbackTabPort::new(make_relay(false), Some(headless.clone()));
    assert!(!port.desktop_ready());
    assert!(port.headless_ready());

    let value = |text: &str| ScreenRelaySecretValue::new(text.to_owned()).unwrap();
    let origin = || ScreenRelayUrl::new("https://app.example").unwrap();
    let own_tab = || tab_ref("env:t1", "tab-1", 1);
    for request in [
        ScreenTabRequest::FillSecret {
            tab_ref: own_tab(),
            target: None,
            origin: origin(),
            kind: ScreenTabSecretFillKind::Secret,
            value: value("pw-canary-1"),
        },
        ScreenTabRequest::FillLogin {
            tab_ref: own_tab(),
            target: None,
            origin: origin(),
            username: value("user-canary"),
            password: value("pw-canary-2"),
        },
        ScreenTabRequest::FillCard {
            tab_ref: own_tab(),
            target: None,
            origin: origin(),
            number: value("4111111111111111"),
            expiry_month: value("12"),
            expiry_year: value("2030"),
            cvc: value("987"),
            name: value("Card Holder"),
        },
    ] {
        let sent = port.send(&ThreadId::new("t1"), request, soon()).await;
        assert!(
            matches!(
                sent,
                TabSend::Answered(ScreenTabOutcome::Refused {
                    reason: ScreenTabRefusalReason::UnsupportedOp,
                    receipt: None,
                    diagnostic: None,
                })
            ),
            "{sent:?}"
        );
    }
    assert!(
        headless.scripted_calls() == 0,
        "a secret fill must be refused before the headless browser is started"
    );
    port.shutdown().await;
}

#[test]
fn fallback_availability_json_covers_all_states() {
    let dir = TempDir::new().unwrap();
    let fake_browser = write_fake_browser_file(&dir);
    let missing_browser = dir.path().join("no-such-chromium");
    // The direct backend's own readiness (no browser is started): an explicit browser is ready only when it exists.
    let direct = |executable_path: PathBuf| {
        Arc::new(HeadlessBrowser::new(HeadlessBrowserConfig {
            executable_path: Some(executable_path),
            chrome_headless_shell_dir: None,
        }))
    };

    // 1. Desktop attached -> available: true
    let relay_attached = make_relay(true);
    let _desktop = FakeDesktop::attach(&relay_attached, |_| None);
    let port_desktop = FallbackTabPort::new(relay_attached, None);
    assert_eq!(
        port_desktop.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    // 2. Desktop detached + headless browser ready -> available: true
    let port_ready = FallbackTabPort::new(make_relay(false), Some(direct(fake_browser.clone())));
    assert_eq!(
        port_ready.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    // 3. Desktop detached + headless browser without a browser binary -> browser_not_installed
    let port_no_browser = FallbackTabPort::new(make_relay(false), Some(direct(missing_browser)));
    assert_eq!(
        port_no_browser.availability_json(),
        json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
    );

    // 4. Neither desktop nor headless -> helper_unavailable
    let port_none = FallbackTabPort::new(make_relay(false), None);
    assert_eq!(
        port_none.availability_json(),
        json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
    );

    // 5. Desktop attached with tabs_unavailable (#7090): never falsely reports available: true when no headless exists,
    //    while keeping is_attached() true for non-tab capabilities like permission_guide.
    let relay_tabs_unavailable = make_relay(true);
    let _seq_unavail = relay_tabs_unavailable.attach_with_tab_availability(
        goat2_contracts::screen_relay::ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef")
            .unwrap(),
        Arc::new(|_, _| true),
        true,
        true,
        false,
    );
    assert!(relay_tabs_unavailable.is_attached());
    assert!(!relay_tabs_unavailable.tabs_available());
    assert!(relay_tabs_unavailable.serves_permission_guide());
    let port_desktop_tabs_unavail = FallbackTabPort::new(relay_tabs_unavailable.clone(), None);
    assert!(!port_desktop_tabs_unavail.desktop_ready());
    assert_eq!(
        port_desktop_tabs_unavail.availability_json(),
        json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
    );
    // With a ready headless browser, FallbackTabPort reports available: true via headless fallback.
    let port_desktop_tabs_unavail_with_headless =
        FallbackTabPort::new(relay_tabs_unavailable, Some(direct(fake_browser)));
    assert!(!port_desktop_tabs_unavail_with_headless.desktop_ready());
    assert_eq!(
        port_desktop_tabs_unavail_with_headless.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    // Every reason the port reports is a known ScreenSurfaceAvailability reason in the contract.
    for port in [&port_no_browser, &port_none, &port_desktop_tabs_unavail] {
        let parsed: goat2_contracts::ScreenSurfaceAvailability =
            serde_json::from_value(port.availability_json()).expect("contract shape");
        assert!(
            parsed.reason.as_ref().is_some_and(|r| !matches!(
                r,
                goat2_contracts::ScreenSurfaceUnavailableReason::Unknown(_)
            )),
            "{parsed:?}"
        );
    }
}

#[tokio::test]
async fn fallback_tab_owner_affinity_prevents_cross_backend_routing() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let desktop1 = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "desktop-tab-1", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        _ => Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: None,
            truncated: false,
            receipt: None,
        }),
    });
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));

    // 1. Open tab on attached desktop -> recorded as desktop-owned, the headless browser never called.
    let desktop_tab = match port
        .send(
            &ThreadId::new("t1"),
            open_req("https://desktop.test"),
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "desktop-tab-1");
            tab
        }
        other => panic!("expected desktop Open Ok, got {other:?}"),
    };
    assert_eq!(desktop1.requests().len(), 1);
    assert!(headless.scripted_calls() == 0);

    // 2. Detach desktop -> operation on desktop tabRef returns Refused(Disconnected) and
    // NEVER routes to the headless browser.
    relay.detach(desktop1.seq);
    assert!(!port.desktop_ready());
    let detached_obs = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: desktop_tab,
                limits: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        detached_obs,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            receipt: None,
            diagnostic: None,
        })
    ));
    assert!(
        headless.scripted_calls() == 0,
        "desktop-owned tabRef must never route to headless when desktop detaches"
    );

    // 3. Open two tabs on headless while desktop is detached -> recorded as headless-owned.
    let headless_tab = match port
        .send(
            &ThreadId::new("t1"),
            open_req("https://headless.test"),
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "tab-1");
            tab
        }
        other => panic!("expected headless Open Ok, got {other:?}"),
    };
    let headless_tab_2 = match port
        .send(
            &ThreadId::new("t1"),
            open_req("https://headless2.test"),
            soon(),
        )
        .await
    {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "tab-2");
            tab
        }
        other => panic!("expected second headless Open Ok, got {other:?}"),
    };
    assert!(headless.scripted_calls() > 0);

    // 4. Reattach desktop -> operation on headless tabRef STILL routes to headless (never hits
    // desktop!), while a new tabless Open goes to desktop.
    let desktop2 = FakeDesktop::attach(&relay, |req| match req {
        ScreenTabRequest::Open { .. } => Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "desktop-tab-2", 1)),
            value: None,
            truncated: false,
            receipt: None,
        }),
        _ => Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: None,
            truncated: false,
            receipt: None,
        }),
    });
    assert!(port.desktop_ready());

    let headless_obs = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: headless_tab.clone(),
                limits: None,
            },
            soon(),
        )
        .await;
    match headless_obs {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val), ..
        }) => {
            assert_eq!(val.as_value()["title"], "Example Page");
        }
        other => panic!("expected headless Observe Ok, got {other:?}"),
    }
    assert!(
        desktop2.requests().is_empty(),
        "headless-owned tabRef must never route to reattached desktop"
    );

    let new_desktop_tab = port
        .send(
            &ThreadId::new("t1"),
            open_req("https://desktop2.test"),
            soon(),
        )
        .await;
    match new_desktop_tab {
        TabSend::Answered(ScreenTabOutcome::Ok {
            tab_ref: Some(tab), ..
        }) => {
            assert_eq!(tab.tab_id.as_str(), "desktop-tab-2");
        }
        other => panic!("expected new Open to route to desktop, got {other:?}"),
    }
    assert_eq!(desktop2.requests().len(), 1);

    // 5. Closing headless tab routes to headless and forgets ownership; headless shutdown refuses
    // any remaining headless-owned tabRef with Disconnected rather than routing to desktop.
    let headless_close = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Close {
                tab_ref: headless_tab,
                by_person: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        headless_close,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));
    assert_eq!(desktop2.requests().len(), 1);

    port.shutdown().await;
    let closed_headless_obs = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: headless_tab_2,
                limits: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        closed_headless_obs,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            receipt: None,
            diagnostic: None,
        })
    ));
    assert_eq!(
        desktop2.requests().len(),
        1,
        "closed headless-owned tabRef must never fall through to desktop"
    );
}

#[tokio::test]
async fn fallback_refuses_a_profile_tab_on_the_headless_browser_before_sending_it() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let port = FallbackTabPort::new(make_relay(false), Some(headless.clone()));
    let profile: goat2_contracts::screen_relay::ScreenTabProfile =
        serde_json::from_value(json!({"profileId": "work"})).unwrap();
    let sent = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::OpenWithProfile {
                url: goat2_contracts::screen_relay::ScreenRelayUrl::new("https://example.com")
                    .unwrap(),
                profile,
            },
            soon(),
        )
        .await;
    assert!(
        matches!(
            sent,
            TabSend::Answered(ScreenTabOutcome::Refused {
                reason: ScreenTabRefusalReason::UnsupportedOp,
                receipt: None,
                diagnostic: None,
            })
        ),
        "a named profile tab never falls back to the headless browser's default profile: {sent:?}"
    );
    assert!(
        headless.scripted_calls() == 0,
        "refused before touching the headless browser"
    );
    port.shutdown().await;
}

// ---- Track 6A-2: the agent browser policy follows settings into both browsers ----

type HeldFrames = Arc<std::sync::Mutex<Vec<goat2_contracts::subscribe::HostFrame>>>;

fn policy_relay(blocked_hosts: bool) -> (Arc<TabRelay>, u64, HeldFrames) {
    let relay = Arc::new(TabRelay::with_credential(new_credential()));
    relay.set_environment("env".into());
    let frames: HeldFrames = Arc::default();
    let held = frames.clone();
    let seq = relay.attach_with_caps(
        goat2_contracts::screen_relay::ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef")
            .unwrap(),
        Arc::new(move |frame, _gate| {
            held.lock().unwrap().push(frame);
            true
        }),
        false,
        blocked_hosts,
    );
    (relay, seq, frames)
}

async fn settle_policy() {
    for _ in 0..20 {
        tokio::task::yield_now().await;
    }
    tokio::time::sleep(Duration::from_millis(30)).await;
}

/// Every settings change reaches a capable desktop at once with the next generation; a write that changes nothing
/// sends nothing.
#[tokio::test]
async fn settings_changes_are_pushed_to_a_capable_desktop_with_growing_generations() {
    let (relay, _, frames) = policy_relay(true);
    let port = Arc::new(FallbackTabPort::new(relay, None));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    port.set_browser_policy(
        Arc::new(crate::screen::browser_policy::SettingsBrowserPolicy::new(
            rx.clone(),
        )),
        rx,
    );
    settle_policy().await;
    tx.send_modify(|s| s.blocked_browser_hosts = vec!["example.com".to_owned()]);
    settle_policy().await;
    tx.send_modify(|s| s.memory_enabled = !s.memory_enabled);
    settle_policy().await;
    tx.send_modify(|s| s.enable_agent_browser_access = false);
    settle_policy().await;
    let pushed: Vec<(u64, bool, Vec<String>)> = frames
        .lock()
        .unwrap()
        .iter()
        .filter_map(|frame| match frame {
            goat2_contracts::subscribe::HostFrame::ScreenBrowserPolicy { policy } => Some((
                policy.generation,
                policy.agent_access,
                policy.blocked_browser_hosts.clone(),
            )),
            _ => None,
        })
        .collect();
    let hosts = vec!["example.com".to_owned()];
    assert_eq!(
        pushed,
        vec![
            (0, true, vec![]),
            (1, true, vec![]),
            (2, true, hosts.clone()),
            (3, false, hosts),
        ],
        "attach pushes the relay's initial policy, then one push per real change"
    );
}

/// The headless browser gets every settings change too, and a tab call never runs under an older policy: the
/// port applies the live settings before each send.
#[tokio::test]
async fn settings_changes_reach_the_headless_browser_before_its_next_call() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let port = Arc::new(FallbackTabPort::new(
        make_relay(false),
        Some(headless.clone()),
    ));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    port.set_browser_policy(
        Arc::new(crate::screen::browser_policy::SettingsBrowserPolicy::new(
            rx.clone(),
        )),
        rx,
    );
    tx.send_modify(|s| s.blocked_browser_hosts = vec!["example.com".to_owned()]);
    let sent = port
        .send(
            &ThreadId::new("t1"),
            open_req("https://allowed.test"),
            soon(),
        )
        .await;
    assert!(
        matches!(sent, TabSend::Answered(ScreenTabOutcome::Ok { .. })),
        "{sent:?}"
    );
    let policy = headless.scripted_policy().expect("policy pushed");
    assert!(policy.agent_access);
    assert_eq!(policy.blocked_browser_hosts, vec!["example.com".to_owned()]);
    let first = policy.generation;
    tx.send_modify(|s| s.enable_agent_browser_access = false);
    let _ = port
        .send(
            &ThreadId::new("t1"),
            open_req("https://allowed.test"),
            soon(),
        )
        .await;
    let policy = headless.scripted_policy().expect("policy pushed");
    assert!(!policy.agent_access);
    assert!(policy.generation > first);
    port.shutdown().await;
}

/// A desktop that cannot enforce the policy gets Close for every agent tab it has shown once the policy turns
/// restrictive, and no other request.
#[tokio::test]
async fn an_incapable_desktop_has_its_agent_tabs_closed_when_the_policy_turns_restrictive() {
    let (relay, seq, frames) = policy_relay(false);
    let key = goat2_contracts::screen_relay::ScreenRelayThreadKey::new("env:t".to_owned()).unwrap();
    let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: goat2_contracts::ThreadId::new("env:t"),
        tab_id: ScreenRelayTabId::new("tab-1").unwrap(),
        generation: 1,
    };
    assert!(relay.event(
        seq,
        &key,
        &tab_ref,
        &goat2_contracts::screen_relay::ScreenTabEventKind::State,
        None
    ));
    let port = Arc::new(FallbackTabPort::new(relay, None));
    let (tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings::default());
    port.set_browser_policy(
        Arc::new(crate::screen::browser_policy::SettingsBrowserPolicy::new(
            rx.clone(),
        )),
        rx,
    );
    settle_policy().await;
    assert!(
        frames.lock().unwrap().is_empty(),
        "a permissive policy needs no teardown"
    );
    tx.send_modify(|s| s.blocked_browser_hosts = vec!["example.com".to_owned()]);
    settle_policy().await;
    let sent = frames.lock().unwrap().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert!(matches!(
        &sent[0],
        goat2_contracts::subscribe::HostFrame::ScreenTabRequest {
            request: ScreenTabRequest::Close { tab_ref: closed, .. },
            ..
        } if closed.tab_id.as_str() == "tab-1"
    ));
}

/// An incapable desktop that attaches after the policy turned restrictive (a reconnect) also has its agent tabs closed:
/// a missing attachment is never treated as enforced.
#[tokio::test]
async fn an_incapable_desktop_attaching_under_a_restrictive_policy_has_its_agent_tabs_closed() {
    let (relay, seq, _frames) = policy_relay(false);
    let key = goat2_contracts::screen_relay::ScreenRelayThreadKey::new("env:t".to_owned()).unwrap();
    let tab_ref = goat2_contracts::screen_relay::ScreenTabRef {
        thread_id: goat2_contracts::ThreadId::new("env:t"),
        tab_id: ScreenRelayTabId::new("tab-2").unwrap(),
        generation: 1,
    };
    assert!(relay.event(
        seq,
        &key,
        &tab_ref,
        &goat2_contracts::screen_relay::ScreenTabEventKind::State,
        None
    ));
    relay.detach(seq);
    let port = Arc::new(FallbackTabPort::new(relay.clone(), None));
    let (_tx, rx) = tokio::sync::watch::channel(goat2_contracts::HostSettings {
        blocked_browser_hosts: vec!["example.com".to_owned()],
        ..Default::default()
    });
    port.set_browser_policy(
        Arc::new(crate::screen::browser_policy::SettingsBrowserPolicy::new(
            rx.clone(),
        )),
        rx,
    );
    settle_policy().await;
    let again: HeldFrames = Arc::default();
    let held = again.clone();
    relay.attach_with_caps(
        goat2_contracts::screen_relay::ScreenRelayEpoch::new("0123456789abcdef0123456789abcdef")
            .unwrap(),
        Arc::new(move |frame, _gate| {
            held.lock().unwrap().push(frame);
            true
        }),
        false,
        false,
    );
    settle_policy().await;
    let sent = again.lock().unwrap().clone();
    assert!(
        sent.iter().any(|frame| matches!(
            frame,
            goat2_contracts::subscribe::HostFrame::ScreenTabRequest {
                request: ScreenTabRequest::Close { tab_ref: closed, .. },
                ..
            } if closed.tab_id.as_str() == "tab-2"
        )),
        "{sent:?}"
    );
}

fn select_tab(id: &str, mention: Option<&str>) -> ScreenTabRequest {
    ScreenTabRequest::SelectTab {
        tab_id: ScreenRelayTabId::new(id),
        url: None,
        mention_id: mention.and_then(ScreenRelayTabId::new),
        identity: None,
    }
}

fn ops(desktop: &FakeDesktop) -> Vec<String> {
    desktop
        .requests()
        .iter()
        .map(|(_, _, request)| {
            serde_json::to_value(request).unwrap()["op"]
                .as_str()
                .unwrap()
                .to_owned()
        })
        .collect()
}

/// The person's mention is what lets the desktop bind a tab they opened. A plain select stays a select, and only a
/// desktop that does not know claims gets the select instead.
#[tokio::test]
async fn a_mentioned_tab_is_claimed_and_only_an_older_desktop_gets_the_select() {
    use super::super::claim_run;
    let thread = ThreadId::new("t1");
    for (reason, expected) in [
        (None, vec!["claim_external_tab"]),
        (
            Some(ScreenTabRefusalReason::UnsupportedOp),
            vec!["claim_external_tab", "select_tab"],
        ),
        (
            Some(ScreenTabRefusalReason::TabClosed),
            vec!["claim_external_tab"],
        ),
    ] {
        let relay = make_relay(true);
        let desktop = FakeDesktop::attach(&relay, move |req| {
            Some(match (req, &reason) {
                (ScreenTabRequest::ClaimExternalTab { .. }, Some(reason)) => {
                    ScreenTabOutcome::Refused {
                        reason: reason.clone(),
                        receipt: None,
                        diagnostic: None,
                    }
                }
                _ => ScreenTabOutcome::Ok {
                    tab_ref: Some(tab_ref("env:t1", "mine", 5)),
                    value: None,
                    truncated: false,
                    receipt: None,
                },
            })
        });
        let port = FallbackTabPort::new(relay, None);
        let sent = port.send(&thread, select_tab("mine", Some("tab_1")), soon());
        claim_run::scope("run", sent).await;
        assert_eq!(ops(&desktop), expected);
        let claim = desktop.requests().remove(0).2;
        assert!(
            matches!(&claim, ScreenTabRequest::ClaimExternalTab { engine, tab_id, mention_id: Some(mention), .. }
                if *engine == goat2_contracts::BrowserEngine::Builtin && tab_id.as_str() == "mine" && mention.as_str() == "tab_1"),
            "{claim:?}"
        );
        port.send(&thread, select_tab("mine", None), soon()).await;
        assert_eq!(ops(&desktop).last().unwrap(), "select_tab");
        assert_eq!(desktop.requests().len(), expected.len() + 1);
    }
}

/// A claim records which browser holds the tab, so a later call never falls through to the other one.
#[tokio::test]
async fn a_claimed_tab_stays_with_the_desktop_after_it_detaches() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "mine", 5)),
            value: None,
            truncated: false,
            receipt: None,
        })
    });
    let port = FallbackTabPort::new(relay.clone(), Some(headless.clone()));
    let thread = ThreadId::new("t1");
    let claim = port.send(&thread, select_tab("mine", Some("tab_1")), soon());
    super::super::claim_run::scope("run", claim).await;
    assert_eq!(
        port.backend_of(&thread, Some("mine")),
        Some(EngineBackend::Desktop)
    );
    relay.detach(desktop.seq);
    let status = ScreenTabRequest::Status {
        tab_ref: tab_ref("env:t1", "mine", 5),
    };
    assert!(matches!(
        port.send(&thread, status, soon()).await,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            ..
        })
    ));
    assert_eq!(headless.scripted_calls(), 0);
}

/// One listing names the tabs of both browsers and says which serves each.
#[tokio::test]
async fn a_listing_covers_desktop_and_headless_tabs_and_names_the_backend() {
    let dir = TempDir::new().unwrap();
    let headless = scripted_browser(&dir);
    let relay = make_relay(true);
    let port = FallbackTabPort::new(relay.clone(), Some(headless));
    let thread = ThreadId::new("t1");
    port.send(&thread, open_req("https://headless.test"), soon())
        .await;
    assert_eq!(
        port.backend_of(&thread, Some("tab-1")),
        Some(EngineBackend::Headless)
    );
    let _desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: None,
            value: ScreenRelayValue::new(
                json!({"tabs": [{"tabId": "desk", "owner": "unclaimed", "origin": "https://a.test", "title": "A"}]}),
            ),
            truncated: false,
            receipt: None,
        })
    });
    let listed = port
        .send(&thread, ScreenTabRequest::ListTabs {}, soon())
        .await;
    let tabs: Vec<_> = listed_tabs(&listed)
        .into_iter()
        .map(|tab| (tab["tabId"].clone(), tab["backend"].clone()))
        .collect();
    assert_eq!(
        tabs,
        [
            (json!("desk"), json!("desktop")),
            (json!("tab-1"), json!("headless"))
        ]
    );
    // The headless tab is still reachable by its id, and a new tab now opens in the desktop.
    assert!(matches!(
        port.send(&thread, select_tab("tab-1", None), soon()).await,
        TabSend::Answered(ScreenTabOutcome::Ok { tab_ref: Some(tab), .. }) if tab.tab_id.as_str() == "tab-1"
    ));
    assert_eq!(port.backend_of(&thread, None), Some(EngineBackend::Desktop));
    // Another thread's listing holds none of these headless tabs.
    let other = port
        .send(&ThreadId::new("t2"), ScreenTabRequest::ListTabs {}, soon())
        .await;
    assert_eq!(listed_tabs(&other).len(), 1);
}
