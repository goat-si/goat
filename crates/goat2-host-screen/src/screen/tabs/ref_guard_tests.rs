use super::super::TabMethod;
use super::*;

fn context() -> super::super::TabCallCtx<'static> {
    static HINTS: crate::screen::ScreenBindingHints = crate::screen::ScreenBindingHints::EMPTY;
    super::super::TabCallCtx {
        binding_hints: &HINTS,
        upload_roots: &[],
        thread: "t",
        run_id: "run",
        turn_id: "turn-direct",
        cell_id: "cell-direct",
        call_id: 2,
        deadline: tokio::time::Instant::now() + std::time::Duration::from_secs(5),
        return_bytes: 65_536,
        image_bytes: 1_048_576,
        cursor_phases: None,
        secret_requests: None,
        site_notes: None,
        browser_policy: &crate::screen::browser_policy::AllowAllBrowserPolicy,
    }
}

async fn invoke(
    relay: &TabRelay,
    target: &Value,
    bindings: &std::sync::Mutex<crate::screen::child::Bindings>,
    method: TabMethod,
    mut args: Value,
) -> Value {
    args["targetRef"] = target.clone();
    let ctx = context();
    super::super::call(
        Some(relay),
        &ctx,
        method,
        &json!({"targetRef":target,"args":[args]}),
        bindings,
        &std::sync::Mutex::new(Vec::new()),
    )
    .await
    .0
}

#[tokio::test]
async fn observation_generations_advance_and_old_refs_never_dispatch() {
    let relay = relay();
    let agent = FakeDesktop::attach(&relay, desktop);
    let (target, bindings) = open_tab_directly(&relay, 65_536).await;
    let call = |method, args| invoke(&relay, &target, &bindings, method, args);
    let first = call(TabMethod::Observe, json!({})).await;
    let second = call(TabMethod::Observe, json!({})).await;
    let old = &first["result"]["v"]["elements"][0]["ref"];
    let new = &second["result"]["v"]["elements"][0]["ref"];
    assert!(new["generation"].as_u64() > old["generation"].as_u64() && old["generation"].is_u64());
    let stale = call(TabMethod::Click, json!({"ref":old})).await;
    assert_eq!(stale["error"]["code"], "stale_ref", "{stale}");
    assert_eq!(stale["error"]["effectStarted"], false);
    assert!(call(TabMethod::Click, json!({"ref":new})).await["result"].is_object());
    assert_eq!(
        agent
            .requests()
            .iter()
            .filter(|r| matches!(r.2, ScreenTabRequest::Click { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn reject_a_ref_when_the_live_document_or_dom_changed() {
    for key in ["surfaceGeneration", "url", "elements"] {
        let relay = relay();
        let calls = std::sync::atomic::AtomicUsize::new(0);
        let agent = FakeDesktop::attach(&relay, move |r| match r {
            ScreenTabRequest::Observe { .. }
                if calls.fetch_add(1, std::sync::atomic::Ordering::SeqCst) > 0 =>
            {
                let mut changed = page();
                match key {
                    "surfaceGeneration" => changed[key] = json!(3),
                    "url" => changed[key] = json!("https://other.test/"),
                    _ => changed[key][0]["name"] = json!("Delete"),
                }
                Some(ok(Some(changed)))
            }
            _ => desktop(r),
        });
        let (target, bindings) = open_tab_directly(&relay, 65_536).await;
        let observed = invoke(&relay, &target, &bindings, TabMethod::Observe, json!({})).await;
        let item = &observed["result"]["v"]["elements"][0]["ref"];
        let stale = invoke(
            &relay,
            &target,
            &bindings,
            TabMethod::Click,
            json!({"ref":item}),
        )
        .await;
        assert_eq!(stale["error"]["code"], "stale_ref", "{key}: {stale}");
        assert!(
            !agent
                .requests()
                .iter()
                .any(|r| matches!(r.2, ScreenTabRequest::Click { .. }))
        );
    }
}

#[tokio::test]
async fn a_timed_out_mutation_requires_an_observation_before_retry() {
    let relay = relay();
    let agent = FakeDesktop::attach(&relay, |r| match r {
        ScreenTabRequest::Click { .. } => Some(ScreenTabOutcome::Unknown {
            reason: serde_json::from_value(json!("timed_out")).unwrap(),
        }),
        _ => desktop(r),
    });
    let (target, bindings) = open_tab_directly(&relay, 65_536).await;
    let call = |method, args| invoke(&relay, &target, &bindings, method, args);
    let click = || call(TabMethod::Click, json!({"selector":"button"}));
    assert_eq!(click().await["error"]["code"], "unknown_outcome");
    assert_eq!(click().await["error"]["code"], "observation_required");
    assert_eq!(
        agent
            .requests()
            .iter()
            .filter(|r| matches!(r.2, ScreenTabRequest::Click { .. }))
            .count(),
        1
    );
    assert!(call(TabMethod::Observe, json!({})).await["result"].is_object());
    assert_eq!(click().await["error"]["code"], "unknown_outcome");
}

#[tokio::test]
async fn every_unconfirmed_mutation_requires_observation_including_an_oversized_reply() {
    for reason in [
        "evaluation_failed",
        "redaction_refused",
        "redaction_history_lost",
        "reply_too_large",
    ] {
        let relay = relay();
        let agent = FakeDesktop::attach(&relay, move |r| match r {
            ScreenTabRequest::Evaluate { .. } if reason == "reply_too_large" => {
                Some(ok(Some(json!({"result":"a".repeat(70_000)}))))
            }
            ScreenTabRequest::Evaluate { .. } => Some(ScreenTabOutcome::Unknown {
                reason: serde_json::from_value(json!(reason)).unwrap(),
            }),
            _ => desktop(r),
        });
        let (target, bindings) = open_tab_directly(&relay, 65_536).await;
        let evaluate = || {
            invoke(
                &relay,
                &target,
                &bindings,
                TabMethod::Evaluate,
                json!({"expression":"window.save()"}),
            )
        };
        let failed = evaluate().await;
        assert_eq!(failed["error"]["code"], reason, "{failed}");
        assert_eq!(
            evaluate().await["error"]["code"],
            "observation_required",
            "{reason}"
        );
        assert_eq!(
            agent
                .requests()
                .iter()
                .filter(|r| matches!(r.2, ScreenTabRequest::Evaluate { .. }))
                .count(),
            1
        );
    }
}

#[tokio::test]
async fn reselecting_a_tab_in_a_later_turn_does_not_authorize_a_retry() {
    let relay = relay();
    let agent = FakeDesktop::attach(&relay, |r| match r {
        ScreenTabRequest::Click { .. } => Some(ScreenTabOutcome::Unknown {
            reason: ScreenTabUnknownReason::LostChannel,
        }),
        _ => desktop(r),
    });
    let s = supervisor(&relay, None);
    let click = "const tab = await screen.tab('tab-2'); try { await tab.click('button'); } catch(e) { return e.code; }";
    let first = cell(&s, "turn-one", "a", click).await;
    assert_eq!(first.frame["value"], "unknown_outcome", "{}", first.frame);
    let next = cell(&s, "turn-two", "b", click).await;
    assert_eq!(
        next.frame["value"], "observation_required",
        "{}",
        next.frame
    );
    assert_eq!(
        agent
            .requests()
            .iter()
            .filter(|r| matches!(r.2, ScreenTabRequest::Click { .. }))
            .count(),
        1
    );
}

#[tokio::test]
async fn cancelling_a_dispatched_click_requires_observation_before_another_effect() {
    let relay = relay();
    let sent = Arc::new(tokio::sync::Notify::new());
    let arrived = sent.clone();
    let agent = FakeDesktop::attach(&relay, move |request| match request {
        ScreenTabRequest::Click { .. } => {
            arrived.notify_one();
            None
        }
        _ => desktop(request),
    });
    let (target, bindings) = open_tab_directly(&relay, 65_536).await;
    let call = |method, args| invoke(&relay, &target, &bindings, method, args);
    // The relay has admitted this click. Drop its future as an emergency stop
    // would, before the desktop confirms whether the page received it.
    tokio::select! {
        () = sent.notified() => {}
        reply = call(TabMethod::Click, json!({"selector":"button"})) => panic!("unexpected reply: {reply}"),
    }
    let submit = || call(TabMethod::PressKey, json!({"key":"Enter"}));
    let blocked = submit().await;
    assert_eq!(
        blocked["error"]["code"], "observation_required",
        "{blocked}"
    );
    assert!(
        !agent
            .requests()
            .iter()
            .any(|r| matches!(r.2, ScreenTabRequest::PressKey { .. }))
    );
    assert!(call(TabMethod::Observe, json!({})).await["result"].is_object());
    assert!(submit().await["result"].is_object());
}

// A failed pipe write and a cancelled write both drop the prepared reply.
async fn drop_reply(
    relay: &TabRelay,
    target: &Value,
    bindings: &std::sync::Mutex<crate::screen::child::Bindings>,
    method: TabMethod,
    mut args: Value,
) {
    args["targetRef"] = target.clone();
    let reply = super::super::call_with_delivery(
        Some(relay),
        &context(),
        method,
        &json!({"targetRef":target,"args":[args]}),
        bindings,
        &std::sync::Mutex::new(Vec::new()),
        super::super::TabClipboardPaste::NotPaste,
    )
    .await;
    assert!(reply.body["result"].is_object(), "{}", reply.body);
    drop(reply);
}

#[tokio::test]
async fn undelivered_action_and_observation_replies_cannot_authorize_retries() {
    for (method, args) in [
        (TabMethod::Click, json!({"selector":"button"})),
        (
            TabMethod::Batch,
            json!({"steps":[
                {"method":"click","args":{"selector":"button"}},
                {"method":"observe","args":{}}
            ]}),
        ),
    ] {
        let relay = relay();
        let agent = FakeDesktop::attach(&relay, desktop);
        let (target, bindings) = open_tab_directly(&relay, 65_536).await;
        let call = |method, args| invoke(&relay, &target, &bindings, method, args);
        let submit = || call(TabMethod::PressKey, json!({"key":"Enter"}));
        drop_reply(&relay, &target, &bindings, method, args).await;
        assert!(
            agent
                .requests()
                .iter()
                .any(|r| matches!(r.2, ScreenTabRequest::Click { .. }))
        );
        assert_eq!(
            submit().await["error"]["code"],
            "observation_required",
            "{method:?}"
        );
        drop_reply(&relay, &target, &bindings, TabMethod::Observe, json!({})).await;
        assert_eq!(submit().await["error"]["code"], "observation_required");
        assert!(call(TabMethod::Observe, json!({})).await["result"].is_object());
        assert!(submit().await["result"].is_object());
    }
}
