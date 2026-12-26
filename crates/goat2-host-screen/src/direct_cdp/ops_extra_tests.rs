use super::{parse_storage_kinds, protected_storage_origin};
use crate::direct_cdp::dynamic_secrets::DynamicSecrets;
use crate::direct_cdp::tab::{redact_dialog_location_field, sanitize_dialog_location};
use serde_json::json;

#[test]
fn identity_provider_and_payment_origins_keep_their_storage() {
    for url in [
        "https://accounts.google.com/signin",
        "https://google.com/",
        "https://login.microsoftonline.com/x",
        "https://checkout.stripe.com/pay",
        "https://www.paypal.com/",
        "https://accounts.google.com./",
    ] {
        assert!(protected_storage_origin(url), "{url}");
    }
    for url in [
        "https://app.example/home",
        "http://127.0.0.1:3000/",
        "file:///tmp/a",
        "not a url",
    ] {
        assert!(!protected_storage_origin(url), "{url}");
    }
}

#[test]
fn storage_kinds_validate_and_map() {
    assert_eq!(parse_storage_kinds(None).unwrap().len(), 6);
    assert_eq!(
        parse_storage_kinds(Some(&json!(["indexed_db", "session_storage"]))).unwrap(),
        vec!["indexed_db", "session_storage"]
    );
    assert!(parse_storage_kinds(Some(&json!([]))).is_none());
    assert!(parse_storage_kinds(Some(&json!(["cookies", "cookies"]))).is_none());
    assert!(parse_storage_kinds(Some(&json!(["other"]))).is_none());
}

#[tokio::test]
async fn clear_storage_in_real_browser() {
    use crate::direct_cdp::{
        port::{DirectCdpConfig, DirectCdpTabPort},
        process,
    };
    use crate::screen::relay::TabSend;
    use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabRequest};
    use std::time::Duration;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};
    use tokio::time::Instant;
    if process::resolve_browser(None, None).is_none() {
        eprintln!("NOT RUN: no Chromium on this machine");
        return;
    }
    let listener = crate::direct_cdp::test_support::page_listener().await;
    let port_number = listener.local_addr().unwrap().port();
    let server = tokio::spawn(async move {
        while let Ok((mut stream, _)) = listener.accept().await {
            tokio::spawn(async move {
                let mut buf = [0; 4096];
                let _ = stream.read(&mut buf).await;
                let body = "<html><body><p id='state'></p><script>document.querySelector('#state').textContent = sessionStorage.getItem('test') || 'empty'; sessionStorage.setItem('test', 'present');</script></body></html>";
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
            });
        }
    });
    let port = DirectCdpTabPort::new(DirectCdpConfig::for_host(None, None));
    let thread = ScreenRelayThreadKey::new("env:thr").unwrap();
    async fn send(
        port: &DirectCdpTabPort,
        thread: &ScreenRelayThreadKey,
        request: serde_json::Value,
    ) -> serde_json::Value {
        let request: ScreenTabRequest = serde_json::from_value(request).unwrap();
        match port
            .send(
                thread,
                request,
                Instant::now() + Duration::from_secs(30),
                &[],
            )
            .await
        {
            TabSend::Answered(outcome) => serde_json::to_value(outcome).unwrap(),
            other => panic!("not answered: {other:?}"),
        }
    }
    let opened = send(
        &port,
        &thread,
        json!({"op":"open", "url":format!("http://127.0.0.1:{port_number}/")}),
    )
    .await;
    assert_eq!(opened["kind"], "ok", "{opened}");
    let tab = opened["tabRef"].clone();
    let no_dialog = send(
        &port,
        &thread,
        json!({"op":"dialog", "tabRef":tab, "accept":true}),
    )
    .await;
    assert_eq!(no_dialog["kind"], "refused", "{no_dialog}");
    assert_eq!(no_dialog["reason"], "no_open_dialog", "{no_dialog}");
    let reload = send(&port, &thread, json!({"op":"reload", "tabRef":tab})).await;
    assert_eq!(reload["kind"], "ok", "{reload}");
    let before = send(&port, &thread, json!({"op":"observe", "tabRef":tab})).await;
    assert!(before.to_string().contains("present"), "{before}");
    let cleared = send(
        &port,
        &thread,
        json!({"op":"clear_storage", "tabRef":tab, "storages":["session_storage"]}),
    )
    .await;
    assert_eq!(cleared["kind"], "ok", "{cleared}");
    let reload = send(&port, &thread, json!({"op":"reload", "tabRef":tab})).await;
    assert_eq!(reload["kind"], "ok", "{reload}");
    let after = send(&port, &thread, json!({"op":"observe", "tabRef":tab})).await;
    assert!(after.to_string().contains("empty"), "{after}");
    port.shutdown().await;
    server.abort();
}

#[test]
fn dialog_location_sanitizes_query_fragment_credentials_and_omits_unparseable() {
    let (origin, url) = sanitize_dialog_location(Some(
        "https://user:pass@Sub.Example.COM:443/checkout/step?token=secret-123&code=9#frag-secret",
    ));
    assert_eq!(origin.as_deref(), Some("https://sub.example.com"));
    assert_eq!(
        url.as_deref(),
        Some("https://sub.example.com/checkout/step")
    );

    let (origin2, url2) =
        sanitize_dialog_location(Some("http://127.0.0.1:8080/dialog?pw=hunter2#hash"));
    assert_eq!(origin2.as_deref(), Some("http://127.0.0.1:8080"));
    assert_eq!(url2.as_deref(), Some("http://127.0.0.1:8080/dialog"));

    for bad in [
        None,
        Some(""),
        Some("   "),
        Some("not a url ?secret=1"),
        Some("about:blank"),
        Some("data:text/html,<script>alert('secret')</script>"),
        Some("javascript:alert('secret')"),
        Some("file:///etc/passwd"),
        Some("blob:https://example.com/1234"),
    ] {
        assert_eq!(sanitize_dialog_location(bad), (None, None), "for {bad:?}");
    }

    // P1-1: lowercase percent-encoding, prefix collisions, whitespace secrets, Luhn cards, max_chars=0.
    let redacted_pct = redact_dialog_location_field(
        "https://app.example/a%2fb%3ac/4111111111111111/abcdef",
        &DynamicSecrets::of_values(&["   ", "abc", "abcdef", "a/b:c"]),
        8192,
        false,
    );
    assert!(!redacted_pct.contains("a%2fb%3ac"), "{redacted_pct}");
    assert!(!redacted_pct.contains("4111111111111111"), "{redacted_pct}");
    assert!(!redacted_pct.contains("abcdef"), "{redacted_pct}");
    assert!(
        !redacted_pct.ends_with("def"),
        "prefix collision leaked tail: {redacted_pct}"
    );
    assert_eq!(
        redact_dialog_location_field(
            "https://app.example",
            &DynamicSecrets::default(),
            8192,
            true
        ),
        "https://app.example"
    );
    assert_eq!(
        redact_dialog_location_field(
            "https://app.example/x",
            &DynamicSecrets::default(),
            0,
            false
        ),
        ""
    );
}

#[tokio::test]
async fn dialog_event_observe_and_dialog_op_preserve_sanitized_origin_and_url() {
    use crate::direct_cdp::{
        browser::{Browser, SessionRole},
        egress::AgentPolicy,
        events::handle_transport_event,
        guard::LoopbackGrants,
        lifecycle::{HeadlessChromiumLifecycle, TabLifecycleAdapter},
        ops,
        socks::{EgressProxy, ProxyConfig},
        tab::{Controller, TabEntry, TabHandle, TabLifecycleState},
        transport::{CdpError, CdpTarget, CdpTransport, TransportEvent},
    };
    use async_trait::async_trait;
    use serde_json::{Map, Value};
    use std::collections::{HashMap, HashSet};
    use std::sync::{
        Arc, OnceLock, Weak,
        atomic::{AtomicBool, Ordering},
    };
    use std::time::Duration;
    use tokio::sync::{Notify, mpsc};
    use tokio::time::Instant;

    struct DialogMockTransport {
        fail_cookies: AtomicBool,
        fail_handle_dialog: AtomicBool,
        /// The browser fed the events the fake page sends while a call is in flight.
        browser: OnceLock<Weak<Browser>>,
        /// A dialog the fake page opened is pending: like Chromium, page script calls wait.
        page_paused: AtomicBool,
        /// The next answered dialog chains into a prompt whose opening event lands first.
        chain_on_answer: AtomicBool,
        /// A page script call waited out its deadline behind a dialog.
        call_ran_out: AtomicBool,
    }
    impl DialogMockTransport {
        fn page_opens_dialog(&self, kind: &str) {
            let browser = self.browser.get().and_then(Weak::upgrade).expect("browser");
            self.page_paused.store(true, Ordering::SeqCst);
            handle_transport_event(
                &browser,
                TransportEvent::Cdp {
                    target: CdpTarget::chrome_tab(77, None),
                    method: "Page.javascriptDialogOpening".to_owned(),
                    params: json!({"type": kind, "message": "Next", "url": "https://top.example/next"}),
                },
            );
        }
    }
    #[async_trait]
    impl CdpTransport for DialogMockTransport {
        async fn call(
            &self,
            _target: &CdpTarget,
            method: &str,
            _params: Value,
            deadline: Instant,
        ) -> Result<Value, CdpError> {
            match method {
                "Network.getCookies" | "Storage.getCookies" => {
                    if self.fail_cookies.load(Ordering::SeqCst) {
                        Err(CdpError::Closed)
                    } else {
                        Ok(json!({"cookies": [{"value": "CookiePathSecret77"}]}))
                    }
                }
                "Page.createIsolatedWorld" => Ok(json!({"executionContextId": 9})),
                "Runtime.callFunctionOn" => {
                    if self.page_paused.load(Ordering::SeqCst) {
                        tokio::time::sleep_until(deadline).await;
                        self.call_ran_out.store(true, Ordering::SeqCst);
                        return Err(CdpError::Timeout);
                    }
                    Ok(json!({
                        "result": {"value": {"values": ["FreshPwSecret42"], "complete": true}}
                    }))
                }
                "Page.handleJavaScriptDialog" => {
                    if self.fail_handle_dialog.load(Ordering::SeqCst) {
                        Err(CdpError::Closed)
                    } else {
                        self.page_paused.store(false, Ordering::SeqCst);
                        if self.chain_on_answer.swap(false, Ordering::SeqCst) {
                            self.page_opens_dialog("prompt");
                        }
                        Ok(json!({}))
                    }
                }
                _ => Ok(json!({})),
            }
        }

        fn is_closed(&self) -> bool {
            false
        }

        async fn close(&self) {}
    }

    let transport = Arc::new(DialogMockTransport {
        fail_cookies: AtomicBool::new(false),
        fail_handle_dialog: AtomicBool::new(false),
        browser: OnceLock::new(),
        page_paused: AtomicBool::new(false),
        chain_on_answer: AtomicBool::new(false),
        call_ran_out: AtomicBool::new(false),
    });
    let lifecycle: Arc<dyn TabLifecycleAdapter> =
        Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (_tx, rx) = mpsc::unbounded_channel();
    let policy = Arc::new(AgentPolicy::default);
    let browser = Browser::from_external_transport(
        transport.clone(),
        lifecycle,
        rx,
        policy.clone(),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    transport
        .browser
        .set(Arc::downgrade(&browser))
        .expect("browser set once");
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: false,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .expect("proxy");
    let ctx = Arc::new(crate::direct_cdp::tab::Context {
        id: "ctx-dlg".to_owned(),
        thread_key: "thr-dlg".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    {
        let mut st = browser.state.lock().expect("lock");
        st.sessions.insert(
            "sess-main".to_owned(),
            SessionRole::Tab("tab-dlg-1".to_owned()),
        );
        st.sessions.insert(
            "sess-oopif".to_owned(),
            SessionRole::Child {
                tab: Some("tab-dlg-1".to_owned()),
                context: Some("ctx-dlg".to_owned()),
                worker_url: None,
            },
        );
        st.tabs.insert(
            "tab-dlg-1".to_owned(),
            TabEntry {
                tab_id: "tab-dlg-1".to_owned(),
                thread_key: "thr-dlg".to_owned(),
                generation: 1,
                target_id: "target-1".to_owned(),
                session_id: "sess-main".to_owned(),
                external_tab_id: Some(77),
                agent_owned: true,
                lifecycle_state: TabLifecycleState::Attached,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main".to_owned(),
                context: ctx,
                url: "https://top.example/start".to_owned(),
                title: "Start".to_owned(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                network: Default::default(),
                routes: Default::default(),
                downloads: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: vec!["SeenFieldSecret88".to_owned()],
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                dialog_seq: 0,
                emulation: None,
                world: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                paint_state: Default::default(),
                changed: Arc::new(Notify::new()),
                load_fired: true,
                pierced_closed_nodes: HashSet::new(),
                pending_file_chooser: None,
                screenshot_scale: None,
                oopif: Default::default(),
            },
        );
    }

    let handle = TabHandle {
        browser: browser.clone(),
        tab_id: "tab-dlg-1".to_owned(),
        session_id: "sess-main".to_owned(),
        external_tab_id: Some(77),
        request_id: "req-dlg-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(10),
        frame: None,
    };

    // 1. P0-1 & P1-2: Same-origin dialog with unswept password in path + query/fragment/cookie/seen secrets.
    // While paused, observe() MUST withhold dialog.url (emits SOP-enforced origin only).
    // After dialog settlement resumes scripts, dialog() sweeps field_secrets and emits sent:true + origin + redacted url.
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(77, None),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({
                "type": "confirm",
                "message": "raw secret message",
                "url": "https://user:pass@Top.EXAMPLE:443/pay/FreshPwSecret42/CookiePathSecret77/SeenFieldSecret88?token=QuerySecret999#FragSecret888"
            }),
        },
    );

    let obs = ops::dispatch(&handle, "observe", &Map::new(), &[]).await;
    assert_eq!(obs["kind"], "ok", "{obs}");
    let dlg = &obs["value"]["dialog"];
    assert_eq!(dlg["seq"], 1, "{obs}");
    assert_eq!(dlg["type"], "confirm", "{obs}");
    assert_eq!(dlg["origin"], "https://top.example", "{obs}");
    assert!(
        dlg.get("url").is_none(),
        "paused observe must withhold dialog.url path: {obs}"
    );
    let obs_str = obs.to_string();
    for secret in [
        "user:pass",
        "FreshPwSecret42",
        "QuerySecret999",
        "FragSecret888",
        "CookiePathSecret77",
        "SeenFieldSecret88",
        "raw secret message",
    ] {
        assert!(!obs_str.contains(secret), "leaked {secret}: {obs}");
    }

    let mut req = Map::new();
    req.insert("accept".into(), json!(true));
    let answered = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(answered["kind"], "ok", "{answered}");
    assert_eq!(answered["receipt"]["kind"], "dispatched", "{answered}");
    assert_eq!(answered["value"]["sent"], true, "{answered}");
    assert_eq!(
        answered["value"]["origin"], "https://top.example",
        "{answered}"
    );
    assert!(
        answered["value"]["url"]
            .as_str()
            .is_some_and(|u| u.starts_with("https://top.example/pay/")),
        "{answered}"
    );
    let ans_str = answered.to_string();
    for secret in [
        "user:pass",
        "FreshPwSecret42",
        "QuerySecret999",
        "FragSecret888",
        "CookiePathSecret77",
        "SeenFieldSecret88",
    ] {
        assert!(!ans_str.contains(secret), "leaked {secret}: {answered}");
    }

    // 2. Cross-origin OOPIF dialog: observe & dialog emit origin (with sent:true on dialog) and omit url fail-closed.
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(77, Some("sess-oopif".to_owned())),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({
                "type": "confirm",
                "message": "Confirm iframe?",
                "url": "https://Sub.Frame.EXAMPLE:443/embed/IframeOnlySecret55?k=v#h"
            }),
        },
    );
    let obs_oopif = ops::dispatch(&handle, "observe", &Map::new(), &[]).await;
    assert_eq!(
        obs_oopif["value"]["dialog"]["origin"],
        "https://sub.frame.example"
    );
    assert!(obs_oopif["value"]["dialog"].get("url").is_none());
    assert!(!obs_oopif.to_string().contains("IframeOnlySecret55"));

    let ans_oopif = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(ans_oopif["value"]["sent"], true, "{ans_oopif}");
    assert_eq!(
        ans_oopif["value"]["origin"], "https://sub.frame.example",
        "{ans_oopif}"
    );
    assert!(ans_oopif["value"].get("url").is_none(), "{ans_oopif}");
    assert!(!ans_oopif.to_string().contains("IframeOnlySecret55"));

    // 3. Unparseable / non-HTTP(S) dialog URL omits origin & url cleanly (100% backward compatible).
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(77, None),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({
                "type": "prompt",
                "message": "Enter",
                "url": "data:text/html,secret-payload"
            }),
        },
    );
    let obs_unparseable = ops::dispatch(&handle, "observe", &Map::new(), &[]).await;
    assert_eq!(obs_unparseable["kind"], "ok", "{obs_unparseable}");
    assert_eq!(obs_unparseable["value"]["dialog"]["type"], "prompt");
    assert!(obs_unparseable["value"]["dialog"].get("origin").is_none());
    assert!(obs_unparseable["value"]["dialog"].get("url").is_none());
    assert!(!obs_unparseable.to_string().contains("secret-payload"));

    let answered_unparseable = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(answered_unparseable["kind"], "ok", "{answered_unparseable}");
    assert!(answered_unparseable.get("value").is_none());

    // 4. Fail-closed: if cookie_values cannot be read during `dialog`, omit `url` while keeping `sent:true` + `origin`.
    transport.fail_cookies.store(true, Ordering::SeqCst);
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(77, None),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({
                "type": "alert",
                "message": "Hi",
                "url": "https://top.example/maybe-cookie-in-path?q=1"
            }),
        },
    );
    let answered_fail_closed = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(answered_fail_closed["kind"], "ok", "{answered_fail_closed}");
    assert_eq!(
        answered_fail_closed["value"]["sent"], true,
        "{answered_fail_closed}"
    );
    assert_eq!(
        answered_fail_closed["value"]["origin"], "https://top.example",
        "{answered_fail_closed}"
    );
    assert!(
        answered_fail_closed["value"].get("url").is_none(),
        "must omit url when cookies cannot be read: {answered_fail_closed}"
    );

    // 5. Failed Page.handleJavaScriptDialog returns lost_channel and preserves tab.dialog.
    transport.fail_handle_dialog.store(true, Ordering::SeqCst);
    handle_transport_event(
        &browser,
        TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(77, None),
            method: "Page.javascriptDialogOpening".to_owned(),
            params: json!({"type": "alert", "message": "Hi", "url": "https://top.example/x"}),
        },
    );
    let failed_cdp = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(failed_cdp["kind"], "unknown", "{failed_cdp}");
    assert!(
        browser
            .with_tab("tab-dlg-1", |t| t.dialog.is_some())
            .unwrap_or(false)
    );

    // 6. One dialog chained into the next, as a confirm into a prompt (#6564): the prompt's opening
    // event is recorded before the answer to the first dialog returns. Answering keeps the prompt
    // pending, sends no page script into the paused page, and the next observe reports the prompt.
    transport.fail_handle_dialog.store(false, Ordering::SeqCst);
    transport.fail_cookies.store(false, Ordering::SeqCst);
    let handle = TabHandle {
        request_id: "req-dlg-2".to_owned(),
        deadline: Instant::now() + Duration::from_secs(30),
        frame: None,
        ..handle
    };
    let answered_seq = browser
        .with_tab("tab-dlg-1", |t| t.dialog.as_ref().map(|d| d.seq))
        .flatten()
        .expect("alert from step 5 still pending");
    transport.chain_on_answer.store(true, Ordering::SeqCst);
    let answered_chained = ops::dispatch(&handle, "dialog", &req, &[]).await;
    assert_eq!(answered_chained["kind"], "ok", "{answered_chained}");
    assert!(
        answered_chained["value"].get("url").is_none(),
        "no complete sweep while the prompt pauses the page: {answered_chained}"
    );
    assert_eq!(
        browser
            .with_tab("tab-dlg-1", |t| t
                .dialog
                .as_ref()
                .map(|d| (d.seq, d.kind.clone())))
            .flatten(),
        Some((answered_seq + 1, "prompt".to_owned())),
        "answering the confirm must not forget the prompt that opened after it"
    );
    assert!(!transport.call_ran_out.load(Ordering::SeqCst));
    let obs_chained = ops::dispatch(&handle, "observe", &Map::new(), &[]).await;
    assert_eq!(obs_chained["kind"], "ok", "{obs_chained}");
    assert_eq!(
        obs_chained["value"]["dialog"]["type"], "prompt",
        "{obs_chained}"
    );
    assert_eq!(
        obs_chained["value"]["dialog"]["seq"],
        answered_seq + 1,
        "{obs_chained}"
    );
}
