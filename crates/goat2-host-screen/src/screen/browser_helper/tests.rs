//! Shared test helpers and the [FallbackTabPort] routing and affinity tests.

use super::*;
use crate::screen::relay::{fake::FakeDesktop, new_credential};
use goat2_contracts::screen_relay::{ScreenRelayTabId, ScreenRelayUrl};
use std::fs;
use tempfile::TempDir;

pub(super) fn node_binary() -> PathBuf {
    resolve_node_in_path(std::env::var_os("PATH").as_deref())
        .expect("node must be available on PATH for browser_helper tests")
}

pub(super) fn write_mock_script(dir: &TempDir, name: &str, source: &str) -> PathBuf {
    let path = dir.path().join(name);
    fs::write(&path, source).expect("write mock helper script");
    path
}

pub(super) fn write_fake_browser_file(dir: &TempDir) -> PathBuf {
    let path = dir.path().join("fake-chromium");
    fs::write(&path, "fake-browser").expect("write fake browser");
    path
}

pub(super) fn make_config(
    script: PathBuf,
    executable_path: Option<PathBuf>,
) -> BrowserHelperConfig {
    BrowserHelperConfig {
        program: node_binary(),
        args: vec![script.into_os_string()],
        run_as_node: false,
        executable_path,
        chrome_headless_shell_dir: None,
        max_tabs_per_thread: Some(8),
        max_tabs_total: Some(16),
        idle_timeout_ms: Some(60_000),
        init_timeout: Duration::from_secs(10),
    }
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

/// Standard full-featured mock Node helper supporting initialize, probe, tab_request
/// (open, observe, click, close), and shutdown, with optional marker file on spawn.
pub(super) const FULL_MOCK_SCRIPT: &str = r#"
const fs = require("fs");
const readline = require("readline");

const markerPath = process.argv[2] || "";
if (markerPath) {
  fs.writeFileSync(markerPath, "spawned");
}

const EPOCH = "0123456789abcdef0123456789abcdef";
let nextTab = 1;

function send(msg) {
  process.stdout.write(JSON.stringify(msg) + "\n");
}

const rl = readline.createInterface({ input: process.stdin, crlfDelay: Infinity });
rl.on("line", (line) => {
  if (!line.trim()) return;
  const req = JSON.parse(line);
  if (req.method === "initialize") {
    send({
      id: req.id,
      result: {
        protocol: 1,
        epoch: EPOCH,
        browserAvailable: true,
        receivedMaxTabs: req.params.maxTabsPerThread ?? null,
      },
    });
    return;
  }
  if (req.method === "probe") {
    send({ id: req.id, result: { browserAvailable: true } });
    return;
  }
  if (req.method === "shutdown") {
    send({ id: req.id, result: { ok: true } });
    rl.close();
    process.exit(0);
    return;
  }
  if (req.method === "tab_request") {
    const p = req.params;
    const op = p.request.op;
    if (op === "open") {
      const id = "tab-" + nextTab++;
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            tabRef: { threadId: p.threadKey, tabId: id, generation: 1 },
            value: {
              url: p.request.url,
              budgetMs: p.budgetMs,
              deadlineAtMs: p.deadlineAtMs,
              requestId: p.requestId,
            },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "observe") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: {
              url: "http://127.0.0.1:4123/",
              title: "Example Page",
              surfaceGeneration: 1,
              elements: [{ frameId: "main", backendNodeId: 101, role: "button", name: "Go", bounds: { x: 10, y: 20, width: 80, height: 30 } }],
            },
            truncated: false,
          },
        },
      });
      return;
    }
    if (op === "click") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            value: { clicked: true },
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    if (op === "close") {
      send({
        id: req.id,
        result: {
          outcome: {
            kind: "ok",
            truncated: false,
            receipt: { kind: "dispatched", requestId: p.requestId },
          },
        },
      });
      return;
    }
    send({
      id: req.id,
      result: {
        outcome: { kind: "refused", reason: "unsupported_op" },
      },
    });
  }
});
"#;

#[tokio::test]
async fn fallback_desktop_attached_wins_and_never_spawns_helper() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let marker = dir.path().join("helper-spawned");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(marker.clone().into_os_string());
    let helper = Arc::new(BrowserHelperClient::new(cfg));
    let relay = make_relay(true);
    let desktop = FakeDesktop::attach(&relay, |_| {
        Some(ScreenTabOutcome::Ok {
            tab_ref: Some(tab_ref("env:t1", "desktop-tab", 1)),
            value: None,
            truncated: false,
            receipt: None,
        })
    });
    let port = FallbackTabPort::new(relay.clone(), Some(helper));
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
        !marker.exists(),
        "helper must never spawn while desktop is attached"
    );
    port.shutdown().await;
}

#[tokio::test]
async fn fallback_desktop_detached_routes_to_helper_and_enabled_on_disabled_relay() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let fake_browser = write_fake_browser_file(&dir);
    let helper = Arc::new(BrowserHelperClient::new(make_config(
        script,
        Some(fake_browser),
    )));
    // Linux default: desktop relay disabled (serves() == false).
    let relay = make_relay(false);
    assert!(!relay.serves());

    let port = FallbackTabPort::new(relay, Some(helper));
    assert!(
        port.enabled(),
        "enabled() must be true when helper is configured even if desktop relay is disabled"
    );
    assert!(!port.desktop_ready());
    assert!(port.helper_ready());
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
            let tab_ref = tab_ref.expect("tabRef from helper");
            assert_eq!(tab_ref.thread_id.as_str(), "env:t1");
            assert_eq!(tab_ref.tab_id.as_str(), "tab-1");
            assert_eq!(tab_ref.generation, 1);
            let val = value.expect("value from helper");
            assert_eq!(val.as_value()["url"], "https://example.com");
        }
        other => panic!("expected helper Ok, got {other:?}"),
    }
    port.shutdown().await;
}

#[tokio::test]
async fn fallback_cross_thread_tab_ref_refused_before_spawning_helper() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let marker = dir.path().join("should-not-spawn");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(marker.clone().into_os_string());
    let helper = Arc::new(BrowserHelperClient::new(cfg));
    let relay = make_relay(false);
    let port = FallbackTabPort::new(relay, Some(helper));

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
        })
    ));
    assert!(
        !marker.exists(),
        "cross-thread refusal must happen before touching helper"
    );
    port.shutdown().await;
}

/// The headless helper never receives a secret fill: with the desktop detached, every fill is refused
/// `unsupported_op` before a secret value leaves the host, and the helper is not even started.
#[tokio::test]
async fn fallback_helper_backend_refuses_secret_fills_before_any_value_leaves_the_host() {
    use goat2_contracts::screen_relay::{ScreenRelaySecretValue, ScreenTabSecretFillKind};
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let marker = dir.path().join("should-not-spawn");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(marker.clone().into_os_string());
    let helper = Arc::new(BrowserHelperClient::new(cfg));
    let port = FallbackTabPort::new(make_relay(false), Some(helper));
    assert!(!port.desktop_ready());
    assert!(port.helper_ready());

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
                })
            ),
            "{sent:?}"
        );
    }
    assert!(
        !marker.exists(),
        "a secret fill must be refused before the helper is started"
    );
    port.shutdown().await;
}

#[test]
fn fallback_availability_json_covers_all_states() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let fake_browser = write_fake_browser_file(&dir);
    let missing_browser = dir.path().join("no-such-chromium");

    // 1. Desktop attached -> available: true
    let relay_attached = make_relay(true);
    let _desktop = FakeDesktop::attach(&relay_attached, |_| None);
    let port_desktop = FallbackTabPort::new(relay_attached, None);
    assert_eq!(
        port_desktop.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    // 2. Desktop detached + helper ready -> available: true
    let helper_ready = Arc::new(BrowserHelperClient::new(make_config(
        script.clone(),
        Some(fake_browser),
    )));
    let port_ready = FallbackTabPort::new(make_relay(false), Some(helper_ready));
    assert_eq!(
        port_ready.availability_json(),
        json!({"kind": "tab", "available": true})
    );

    // 3. Desktop detached + helper configured without browser binary -> browser_not_installed
    let helper_no_browser = Arc::new(BrowserHelperClient::new(make_config(
        script,
        Some(missing_browser),
    )));
    let port_no_browser = FallbackTabPort::new(make_relay(false), Some(helper_no_browser));
    assert_eq!(
        port_no_browser.availability_json(),
        json!({"kind": "tab", "available": false, "reason": "browser_not_installed"})
    );

    // 4. Neither desktop nor helper -> helper_unavailable
    let port_none = FallbackTabPort::new(make_relay(false), None);
    assert_eq!(
        port_none.availability_json(),
        json!({"kind": "tab", "available": false, "reason": "helper_unavailable"})
    );

    // Every reason the port reports is a known ScreenSurfaceAvailability reason in the contract.
    for port in [&port_no_browser, &port_none] {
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
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let marker = dir.path().join("helper-spawned");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(marker.clone().into_os_string());
    let helper = Arc::new(BrowserHelperClient::new(cfg));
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
    let port = FallbackTabPort::new(relay.clone(), Some(helper));

    // 1. Open tab on attached desktop -> recorded as desktop-owned, helper never spawned.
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
    assert!(!marker.exists());

    // 2. Detach desktop -> operation on desktop tabRef returns Refused(Disconnected) and
    // NEVER spawns or routes to the headless helper.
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
        })
    ));
    assert!(
        !marker.exists(),
        "desktop-owned tabRef must never route to helper when desktop detaches"
    );

    // 3. Open two tabs on helper while desktop is detached -> recorded as helper-owned.
    let helper_tab = match port
        .send(
            &ThreadId::new("t1"),
            open_req("https://helper.test"),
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
        other => panic!("expected helper Open Ok, got {other:?}"),
    };
    let helper_tab_2 = match port
        .send(
            &ThreadId::new("t1"),
            open_req("https://helper2.test"),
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
        other => panic!("expected second helper Open Ok, got {other:?}"),
    };
    assert!(marker.exists());

    // 4. Reattach desktop -> operation on helper tabRef STILL routes to helper (never hits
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

    let helper_obs = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: helper_tab.clone(),
                limits: None,
            },
            soon(),
        )
        .await;
    match helper_obs {
        TabSend::Answered(ScreenTabOutcome::Ok {
            value: Some(val), ..
        }) => {
            assert_eq!(val.as_value()["title"], "Example Page");
        }
        other => panic!("expected helper Observe Ok, got {other:?}"),
    }
    assert!(
        desktop2.requests().is_empty(),
        "helper-owned tabRef must never route to reattached desktop"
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

    // 5. Closing helper tab routes to helper and forgets ownership; helper shutdown refuses
    // any remaining helper-owned tabRef with Disconnected rather than routing to desktop.
    let helper_close = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Close {
                tab_ref: helper_tab,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        helper_close,
        TabSend::Answered(ScreenTabOutcome::Ok { .. })
    ));
    assert_eq!(desktop2.requests().len(), 1);

    port.shutdown().await;
    let closed_helper_obs = port
        .send(
            &ThreadId::new("t1"),
            ScreenTabRequest::Observe {
                interactive_only: None,
                full_page: None,
                scope: None,
                query: None,
                tab_ref: helper_tab_2,
                limits: None,
            },
            soon(),
        )
        .await;
    assert!(matches!(
        closed_helper_obs,
        TabSend::Answered(ScreenTabOutcome::Refused {
            reason: ScreenTabRefusalReason::Disconnected,
            receipt: None,
        })
    ));
    assert_eq!(
        desktop2.requests().len(),
        1,
        "closed helper-owned tabRef must never fall through to desktop"
    );
}

#[tokio::test]
async fn fallback_refuses_a_profile_tab_on_the_helper_before_spawning_it() {
    let dir = TempDir::new().unwrap();
    let script = write_mock_script(&dir, "mock.js", FULL_MOCK_SCRIPT);
    let marker = dir.path().join("should-not-spawn");
    let fake_browser = write_fake_browser_file(&dir);
    let mut cfg = make_config(script, Some(fake_browser));
    cfg.args.push(marker.clone().into_os_string());
    let helper = Arc::new(BrowserHelperClient::new(cfg));
    let port = FallbackTabPort::new(make_relay(false), Some(helper));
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
            })
        ),
        "a named profile tab never falls back to the helper's default profile: {sent:?}"
    );
    assert!(!marker.exists(), "refused before touching the helper");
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
            request: ScreenTabRequest::Close { tab_ref: closed },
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
                request: ScreenTabRequest::Close { tab_ref: closed },
                ..
            } if closed.tab_id.as_str() == "tab-2"
        )),
        "{sent:?}"
    );
}
