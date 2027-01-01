#[cfg(unix)]
#[tokio::test]
async fn app_fill_secret_and_fill_login_never_leak_canary_and_refund_on_pre_type_refusal() {
    use goat2_contracts::{
        RequestId, SecretRequest, SecretRequestAnswer, SecretRequestAnswerInput, SecretRequestKind,
        SecretRequestStatus,
    };
    use goat2_host_screen::secrets::{
        HeldStore, LedgerError, LedgerRequest, SecretRequestLedger, SecretRequests,
        system_clock,
    };

    const CANARY_SECRET: &str = "CANARY-CUA-SECRET-4488";
    const CANARY_USER: &str = "alice-cua@example.test";
    const CANARY_PASS: &str = "CANARY-CUA-LOGIN-9922";

    #[derive(Default)]
    struct TestSecretLedger {
        items: std::sync::Mutex<HashMap<(String, String), SecretRequest>>,
    }

    impl TestSecretLedger {
        fn insert_pending(
            &self,
            thread: &ThreadId,
            request_id: &str,
            kind: SecretRequestKind,
            site_origin: Option<&str>,
        ) {
            let req = SecretRequest {
                request_id: RequestId::new(request_id),
                kind,
                status: SecretRequestStatus::Pending,
                label: "Credential".into(),
                reason: "Test".into(),
                site_origin: site_origin.map(str::to_owned),
                delivery: None,
                placeholder: None,
                requested_by: thread.clone(),
                device: None,
            };
            self.items
                .lock()
                .unwrap()
                .insert((thread.as_str().to_owned(), request_id.to_owned()), req);
        }
    }

    #[async_trait]
    impl SecretRequestLedger for TestSecretLedger {
        async fn load(
            &self,
            thread_id: &ThreadId,
            request_id: &RequestId,
        ) -> Result<Option<LedgerRequest>, LedgerError> {
            Ok(self
                .items
                .lock()
                .unwrap()
                .get(&(thread_id.as_str().to_owned(), request_id.as_str().to_owned()))
                .cloned()
                .map(|request| LedgerRequest {
                    request,
                    asker_active: true,
                }))
        }

        async fn scope(&self, _thread_id: &ThreadId) -> Result<String, LedgerError> {
            Ok("scope-test".into())
        }

        async fn record(
            &self,
            thread_id: &ThreadId,
            request: &SecretRequest,
        ) -> Result<(), LedgerError> {
            self.items.lock().unwrap().insert(
                (
                    thread_id.as_str().to_owned(),
                    request.request_id.as_str().to_owned(),
                ),
                request.clone(),
            );
            Ok(())
        }
    }

    let dir = tempfile::tempdir().unwrap();
    let log = dir.path().join("calls.log");
    let mode_file = dir.path().join("type_secret_mode");
    let captured_file = dir.path().join("captured_secret_calls.jsonl");
    std::fs::write(&mode_file, "refuse_once").unwrap();

    let extra = format!(
        r#"
        if name == "type_secret":
            # Mirror cua-driver 0.73.1-goat.12: the capability manifest gates every call before
            # the host key is checked, so a manifest without type_secret refuses the host's fill.
            manifest_text = ""
            manifest_path = None
            if "--capability-manifest" in sys.argv:
                idx = sys.argv.index("--capability-manifest")
                manifest_path = sys.argv[idx + 1] if idx + 1 < len(sys.argv) else None
            elif "--socket" in sys.argv:
                # Embedded daemon: the host writes the manifest beside the socket in its state dir.
                idx = sys.argv.index("--socket")
                if idx + 1 < len(sys.argv):
                    manifest_path = os.path.join(os.path.dirname(sys.argv[idx + 1]), "capability-manifest.yaml")
            if manifest_path and os.path.exists(manifest_path):
                with open(manifest_path) as mf:
                    manifest_text = mf.read()
            outside_manifest = '    - "type_secret"' not in manifest_text.split("\n")
            expected_key = os.environ.get("CUA_DRIVER_SECRET_FILL_HOST_KEY", "")
            got_key = args.get("host_authority", "")
            with open({captured:?}, "a") as cf:
                cf.write(json.dumps({{
                    "tool": "type_secret",
                    "outside_manifest": outside_manifest,
                    "key_len": len(expected_key),
                    "key_match": bool(expected_key) and len(expected_key) >= 32 and expected_key == got_key,
                    "text": args.get("text", ""),
                    "pid": args.get("pid"),
                    "window_id": args.get("window_id"),
                }}) + "\n")
            mode = open({mode:?}).read().strip() if os.path.exists({mode:?}) else "ok"
            if outside_manifest:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"dispatched": False, "effect": "refused", "code": "tool_outside_manifest"}})}})
            elif not expected_key or expected_key != got_key:
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"dispatched": False, "effect": "refused", "code": "type_secret_host_only"}})}})
            elif mode == "refuse_once":
                open({mode:?}, "w").write("ok")
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"dispatched": False, "effect": "refused", "code": "window_not_key"}})}})
            elif mode == "fail_second":
                open({mode:?}, "w").write("fail_now")
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"dispatched": True, "effect": "confirmed"}})}})
            elif mode == "fail_now":
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{"dispatched": True, "effect": "partial", "code": "type_secret_refused"}})}})
            elif mode == "ambiguous_text_error":
                send({{"jsonrpc": "2.0", "id": req_id, "result": err_result({{}}, "focus not found; operation not allowed; unsupported after typing")}})
            else:
                send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"dispatched": True, "effect": "confirmed"}})}})
            handled = True
        elif name == "press_key":
            with open({captured:?}, "a") as cf:
                cf.write(json.dumps({{"tool": "press_key", "key": args.get("key")}}) + "\n")
            send({{"jsonrpc": "2.0", "id": req_id, "result": ok_result({{"dispatched": True, "effect": "confirmed"}})}})
            handled = True
"#,
        captured = captured_file.to_str().unwrap(),
        mode = mode_file.to_str().unwrap(),
    );

    let script = fake_mcp_driver_script(super::super::pin::DRIVER_VERSION, None, &log, &extra);
    let exe = write_fake_mcp_executable(dir.path(), "secret-fill-driver", &script);
    let launch = DriverLaunch {
        executable: exe,
        state_dir: dir.path().join("cua"),
        helper: None,
    };
    let desk = Arc::new(Desk::default());
    *desk.answer.lock().unwrap() = Some(AppAnswer::AlwaysAllow);
    let engine = CuaAppEngine::new(Some(launch.clone()), Some(launch), desk);

    let store = Arc::new(HeldStore::open(dir.path().join("secrets")).unwrap());
    let ledger = Arc::new(TestSecretLedger::default());
    let secrets = Arc::new(SecretRequests::new(store, ledger.clone(), None, system_clock()).unwrap());

    let thread = ThreadId::new("thread-a");
    ledger.insert_pending(&thread, "req-plain", SecretRequestKind::Secret, None);
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: RequestId::new("req-plain"),
            answer: SecretRequestAnswer::Save {
                secret: CANARY_SECRET.into(),
            },
        })
        .await
        .unwrap();
    let plain_ref = secrets
        .saved_ref(&thread, &RequestId::new("req-plain"))
        .unwrap();

    ledger.insert_pending(
        &thread,
        "req-web",
        SecretRequestKind::Secret,
        Some("https://bank.example"),
    );
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: RequestId::new("req-web"),
            answer: SecretRequestAnswer::Save {
                secret: "web-only-secret".into(),
            },
        })
        .await
        .unwrap();
    let web_ref = secrets
        .saved_ref(&thread, &RequestId::new("req-web"))
        .unwrap();

    ledger.insert_pending(&thread, "req-login-ok", SecretRequestKind::Login, None);
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: RequestId::new("req-login-ok"),
            answer: SecretRequestAnswer::SaveLogin {
                username: CANARY_USER.into(),
                password: CANARY_PASS.into(),
                authenticator_setup_key: None,
            },
        })
        .await
        .unwrap();
    let login_ok_ref = secrets
        .saved_ref(&thread, &RequestId::new("req-login-ok"))
        .unwrap();

    ledger.insert_pending(&thread, "req-login-partial", SecretRequestKind::Login, None);
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: RequestId::new("req-login-partial"),
            answer: SecretRequestAnswer::SaveLogin {
                username: CANARY_USER.into(),
                password: CANARY_PASS.into(),
                authenticator_setup_key: None,
            },
        })
        .await
        .unwrap();
    let login_partial_ref = secrets
        .saved_ref(&thread, &RequestId::new("req-login-partial"))
        .unwrap();

    wait_fake_driver_startup(
        &log,
        engine.call(
            startup_ctx(),
            AppMethod::BindApp,
            json!({"bundle_id": "com.apple.TextEdit", "window_id": 7}),
        ),
    )
    .await
    .expect("bind TextEdit");

    let mut fill_ctx = bound_ctx();
    fill_ctx.secret_requests = Some(secrets.clone());

    // 1) Pre-typing refusal (`window_not_key`, dispatched=false) MUST return NotSent and refund SecretRef!
    let refused = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": plain_ref.as_str()}),
        )
        .await
        .expect_err("first call refused pre-typing");
    assert_eq!(refused.code(), "window_not_key");
    assert!(refused.nothing_sent());
    assert!(!format!("{refused:?}").contains(CANARY_SECRET));

    // 1b) A browser, a web app or an unknown program never gets a saved secret, whatever the target. Both refs
    // below are filled later, so neither refusal spends one.
    let fills = std::fs::read_to_string(&captured_file).unwrap();
    for app in [
        "com.google.Chrome",
        "com.apple.Safari.WebApp.ABC",
        "/opt/google/chrome/chrome",
        "at.studio.AsideBrowser",
        "pid 42",
        "Some Name",
    ] {
        let real = {
            let mut inner = engine.inner.lock().await;
            let bound = inner.bound.values_mut().next().unwrap();
            let real = (bound.app_id.clone(), bound.bundle_id.clone());
            bound.app_id = app.into();
            bound.bundle_id = app.contains(['.', '/']).then(|| app.into());
            real
        };
        for (method, secret_ref) in [
            (AppMethod::FillSecret, &plain_ref),
            (AppMethod::FillLogin, &login_ok_ref),
        ] {
            let error = engine
                .call(fill_ctx.clone(), method, json!({"secretRef": secret_ref.as_str()}))
                .await
                .expect_err("no saved secret here");
            assert_eq!(error.code(), "unsupported", "{app}");
            assert!(error.nothing_sent());
        }
        let mut inner = engine.inner.lock().await;
        let bound = inner.bound.values_mut().next().unwrap();
        (bound.app_id, bound.bundle_id) = real;
    }
    assert_eq!(std::fs::read_to_string(&captured_file).unwrap(), fills, "nothing was typed");

    // 2) Second call with the refunded SecretRef MUST succeed, verify host_authority, and spend the ref.
    let ok = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": plain_ref.as_str()}),
        )
        .await
        .expect("refunded secretRef fills cleanly");
    assert_eq!(ok.effect, Effect::Started);
    assert_eq!(ok.value["filled"], json!(true));
    assert!(!serde_json::to_string(&ok.value).unwrap().contains(CANARY_SECRET));

    // Third call with spent ref fails with secret_ref_unavailable.
    let spent = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": plain_ref.as_str()}),
        )
        .await
        .expect_err("spent secretRef refused");
    assert_eq!(spent.code(), "secret_ref_unavailable");
    assert!(spent.nothing_sent());

    // 3) Website-bound SecretRef refused with secret_origin_bound without touching driver, and stays usable on web.
    let web_err = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": web_ref.as_str()}),
        )
        .await
        .expect_err("website-bound ref refused on native app");
    assert_eq!(web_err.code(), "secret_origin_bound");
    assert!(web_err.nothing_sent());
    assert!(
        secrets
            .consume_for_origin(&web_ref, &thread, "https://bank.example")
            .await
            .is_ok(),
        "refused web ref stays usable on its site"
    );

    // 4) FillLogin happy path: username -> Tab -> password, zero canary in reply.
    let login_ok = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillLogin,
            json!({"secretRef": login_ok_ref.as_str()}),
        )
        .await
        .expect("fill_login succeeds");
    assert_eq!(login_ok.effect, Effect::Started);
    assert_eq!(login_ok.value["usernameFilled"], json!(true));
    assert_eq!(login_ok.value["passwordFilled"], json!(true));
    let login_ok_json = serde_json::to_string(&login_ok.value).unwrap();
    assert!(!login_ok_json.contains(CANARY_USER));
    assert!(!login_ok_json.contains(CANARY_PASS));

    // 5) FillLogin partial failure (password fails after username typed) spends the ref and reports Started.
    std::fs::write(&mode_file, "fail_second").unwrap();
    let partial_err = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillLogin,
            json!({"secretRef": login_partial_ref.as_str()}),
        )
        .await
        .expect_err("second step partial failure");
    assert_eq!(partial_err.code(), "login_fill_partial");
    assert_eq!(partial_err.effect(), Effect::Started);
    assert!(!format!("{partial_err:?}").contains(CANARY_PASS));
    // Confirm ref was spent (cannot be reused).
    let replay_partial = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillLogin,
            json!({"secretRef": login_partial_ref.as_str()}),
        )
        .await
        .expect_err("partially delivered login ref must be spent");
    assert_eq!(replay_partial.code(), "secret_ref_unavailable");

    // 6) P1-5: Free-form error text containing "not found"/"not allowed"/"unsupported" WITHOUT
    //    structured dispatched=false MUST NOT refund the ref (treat as Effect::Unknown & spend).
    ledger.insert_pending(&thread, "req-ambig", SecretRequestKind::Secret, None);
    secrets
        .answer(SecretRequestAnswerInput {
            thread_id: thread.clone(),
            request_id: RequestId::new("req-ambig"),
            answer: SecretRequestAnswer::Save {
                secret: "CANARY-AMBIG-7733".into(),
            },
        })
        .await
        .unwrap();
    let ambig_ref = secrets
        .saved_ref(&thread, &RequestId::new("req-ambig"))
        .unwrap();
    std::fs::write(&mode_file, "ambiguous_text_error").unwrap();
    let ambig_err = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": ambig_ref.as_str()}),
        )
        .await
        .expect_err("ambiguous isError text without dispatched=false must fail");
    assert_eq!(ambig_err.effect(), Effect::Unknown);
    assert!(!ambig_err.nothing_sent());
    let replay_ambig = engine
        .call(
            fill_ctx.clone(),
            AppMethod::FillSecret,
            json!({"secretRef": ambig_ref.as_str()}),
        )
        .await
        .expect_err("ambiguous error must spend secretRef, never refund on substring match");
    assert_eq!(replay_ambig.code(), "secret_ref_unavailable");

    // Verify every captured type_secret call had a valid >=32-char matching host_authority key.
    let captured_lines: Vec<Value> = std::fs::read_to_string(&captured_file)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    let type_secret_calls: Vec<&Value> = captured_lines
        .iter()
        .filter(|v| v["tool"] == json!("type_secret"))
        .collect();
    assert!(type_secret_calls.len() >= 6);
    for call in &type_secret_calls {
        assert_eq!(call["outside_manifest"], json!(false), "manifest lacks type_secret: {call}");
        assert_eq!(call["key_match"], json!(true), "host_authority mismatch: {call}");
        assert!(call["key_len"].as_u64().unwrap() >= 32);
    }
    assert!(
        captured_lines
            .iter()
            .any(|v| v["tool"] == json!("press_key") && v["key"] == json!("Tab")),
        "FillLogin must advance focus with Tab when passwordTarget is omitted"
    );
}
