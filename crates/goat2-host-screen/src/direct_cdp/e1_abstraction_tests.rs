//! Unit tests for E1 shared `direct_cdp` abstractions: `CdpTransport`, `TabLifecycleAdapter`,
//! COOP `Reattaching` vs permanent detach, `-32000` upload mapping, and fixed 8-char AX password masking.

use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use serde_json::{Value, json};
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

use super::browser::Browser;
use super::egress::AgentPolicy;
use super::events::handle_transport_event;
use super::guard::LoopbackGrants;
use super::lifecycle::{
    ExternalTabSummary, HeadlessChromiumLifecycle, LifecycleError, TabLifecycleAdapter,
};
use super::ops_upload::is_file_access_not_enabled;
use super::redact::{FIXED_PASSWORD_MASK, mask_password_bullets, redact_ax_tree_passwords};
use super::socks::{EgressProxy, ProxyConfig};
use super::tab::{Context, Controller, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport, TransportDetachReason, TransportEvent};

struct StubTransport;

#[async_trait]
impl CdpTransport for StubTransport {
    async fn call(
        &self,
        _target: &CdpTarget,
        method: &str,
        _params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        if method == "Target.createTarget" {
            return Ok(json!({ "targetId": "tgt-stub-1" }));
        }
        if method == "Target.getTargets" {
            return Ok(json!({
                "targetInfos": [{
                    "targetId": "tgt-stub-1",
                    "type": "page",
                    "url": "https://example.test",
                    "title": "Example",
                    "attached": true
                }]
            }));
        }
        Ok(json!({}))
    }

    fn is_closed(&self) -> bool {
        false
    }

    async fn close(&self) {}
}

#[test]
fn fixed_8_char_ax_password_masking_hides_password_length() {
    assert_eq!(FIXED_PASSWORD_MASK.chars().count(), 8);
    // 3 bullets, 12 bullets, and 24 black circles all collapse to the exact same 8-bullet mask.
    assert_eq!(mask_password_bullets("•••"), FIXED_PASSWORD_MASK);
    assert_eq!(mask_password_bullets("••••••••••••"), FIXED_PASSWORD_MASK);
    assert_eq!(
        mask_password_bullets(&"\u{25CF}".repeat(24)),
        FIXED_PASSWORD_MASK
    );
    assert_eq!(
        mask_password_bullets("Password: \u{25E6}\u{25E6} ok"),
        format!("Password: {FIXED_PASSWORD_MASK} ok")
    );

    let mut ax = json!({
        "nodes": [
            {
                "nodeId": "1",
                "value": { "type": "string", "value": "●●●●●●●●●●●●●●●●" },
                "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
            },
            {
                "nodeId": "2",
                "value": { "type": "string", "value": "plain-secret-value" },
                "properties": [{ "name": "protected", "value": { "type": "boolean", "value": true } }]
            },
            {
                "nodeId": "3",
                "name": { "type": "string", "value": "Normal button" },
                "properties": []
            }
        ]
    });
    redact_ax_tree_passwords(&mut ax);
    assert_eq!(ax["nodes"][0]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(ax["nodes"][1]["value"]["value"], FIXED_PASSWORD_MASK);
    assert_eq!(ax["nodes"][2]["name"]["value"], "Normal button");
}

#[test]
fn upload_not_allowed_cdp_error_maps_to_file_access_not_enabled() {
    assert!(is_file_access_not_enabled(&CdpError::Protocol {
        code: -32000,
        message: "Not allowed".to_owned(),
    }));
    assert!(!is_file_access_not_enabled(&CdpError::Protocol {
        code: -32602,
        message: "Invalid parameters".to_owned(),
    }));
    assert!(!is_file_access_not_enabled(&CdpError::Timeout));
}

#[tokio::test]
async fn external_transport_events_drive_coop_reattaching_human_yield_and_devtools() {
    let transport: Arc<dyn CdpTransport> = Arc::new(StubTransport);
    let lifecycle: Arc<dyn TabLifecycleAdapter> =
        Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (_tx, rx) = mpsc::unbounded_channel();
    let policy = Arc::new(AgentPolicy::default);
    let browser = Browser::from_external_transport(
        transport,
        lifecycle.clone(),
        rx,
        policy.clone(),
        false,
        "chrome".to_owned(),
        (8, 32),
    );
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: false,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .expect("proxy");
    let ctx = Arc::new(Context {
        id: "ctx-ext".to_owned(),
        thread_key: "thr-1".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: proxy,
    });

    {
        let mut st = browser.state.lock().expect("lock");
        st.tabs.insert(
            "tab-ext-1".to_owned(),
            TabEntry {
                tab_id: "tab-ext-1".to_owned(),
                thread_key: "thr-1".to_owned(),
                generation: 1,
                target_id: "ext:42".to_owned(),
                session_id: "ext:42".to_owned(),
                external_tab_id: Some(42),
                agent_owned: true,
                lifecycle_state: TabLifecycleState::Attached,
                must_look_again: false,
                frame_sessions: HashMap::new(),
                main_frame_id: "main".to_owned(),
                context: ctx,
                url: "https://example.test".to_owned(),
                title: "Example".to_owned(),
                loader_id: None,
                nav_phase: "loaded",
                surface_generation: 1,
                doc_generation: 1,
                controller: Controller::Agent,
                live: Default::default(),
                logs: Default::default(),
                uploads: Default::default(),
                popup: None,
                seen_secrets: Vec::new(),
                seen_overflow: false,
                sweep: (false, false),
                needs_fresh_observe: false,
                unknown_effect: false,
                kept: None,
                dialog: None,
                emulation: None,
                world: None,
                op_lock: Arc::new(tokio::sync::Mutex::new(())),
                changed: Arc::new(Notify::new()),
                load_fired: true,
            },
        );
    }

    // 1) COOP detach enters Reattaching without dropping the tab, then completes reattach cleanly.
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::TargetClosed,
        },
    );
    let state_after_coop = browser
        .with_tab("tab-ext-1", |t| {
            (t.lifecycle_state.clone(), t.surface_generation)
        })
        .expect("tab survives COOP detach");
    assert!(matches!(
        state_after_coop.0,
        TabLifecycleState::Reattaching { .. }
    ));
    assert_eq!(state_after_coop.1, 2);

    browser.with_tab("tab-ext-1", |t| {
        t.finish_reattaching(Some("ext:42:gen2".to_owned()));
        t.frame_sessions
            .insert("oopif-1".to_owned(), "child-sess-1".to_owned());
    });
    let reattached = browser
        .with_tab("tab-ext-1", |t| {
            (
                t.lifecycle_state.clone(),
                t.must_look_again,
                t.session_id.clone(),
            )
        })
        .expect("tab present after reattach");
    assert_eq!(reattached.0, TabLifecycleState::Attached);
    assert!(reattached.1);
    assert_eq!(reattached.2, "ext:42:gen2");

    let handle = super::tab::TabHandle {
        browser: browser.clone(),
        tab_id: "tab-ext-1".to_owned(),
        session_id: "ext:42:gen2".to_owned(),
        external_tab_id: Some(42),
        request_id: "req-1".to_owned(),
        deadline: Instant::now() + Duration::from_secs(2),
    };
    assert_eq!(
        handle.frame_target("oopif-1"),
        CdpTarget::chrome_tab(42, Some("child-sess-1".to_owned()))
    );
    assert!(
        handle
            .cdp_frame("oopif-1", "DOM.getDocument", json!({}))
            .await
            .is_ok()
    );

    // 2) CanceledByUser transitions to UserInControl (never auto-reattached).
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::CanceledByUser,
        },
    );
    let after_cancel = browser
        .with_tab("tab-ext-1", |t| (t.controller, t.lifecycle_state.clone()))
        .expect("tab present");
    assert_eq!(after_cancel.0, Controller::Human);
    assert!(matches!(
        after_cancel.1,
        TabLifecycleState::UserInControl { .. }
    ));

    // 3) HumanResume sets must_look_again = true and returns controller to Agent.
    handle_transport_event(
        &browser,
        TransportEvent::HumanResume {
            external_tab_id: 42,
        },
    );
    let after_resume = browser
        .with_tab("tab-ext-1", |t| {
            (t.controller, t.must_look_again, t.needs_fresh_observe)
        })
        .expect("tab present");
    assert_eq!(after_resume, (Controller::Agent, true, true));

    // 4) ReplacedWithDevtools transitions to DevtoolsOpen.
    handle_transport_event(
        &browser,
        TransportEvent::Detached {
            external_tab_id: Some(42),
            session_id: None,
            reason: TransportDetachReason::ReplacedWithDevtools,
        },
    );
    assert_eq!(
        browser.with_tab("tab-ext-1", |t| t.lifecycle_state.clone()),
        Some(TabLifecycleState::DevtoolsOpen)
    );

    // 5) TabRemoved drops the tab permanently.
    handle_transport_event(
        &browser,
        TransportEvent::TabRemoved {
            external_tab_id: 42,
        },
    );
    assert!(browser.with_tab("tab-ext-1", |_| ()).is_none());

    // Verify HeadlessChromiumLifecycle open_tab and list_tabs work over StubTransport.
    let deadline = Instant::now() + Duration::from_secs(2);
    let opened: ExternalTabSummary = lifecycle
        .open_tab("thr-1", "https://example.test", deadline)
        .await
        .expect("open_tab");
    assert!(opened.agent_owned);
    let listed = lifecycle.list_tabs(deadline).await.expect("list_tabs");
    assert_eq!(listed.len(), 1);
    assert_eq!(listed[0].url, "https://example.test");
    assert!(matches!(
        lifecycle
            .claim_user_tab("thr-1", 1, None, None, deadline)
            .await,
        Err(LifecycleError::Protocol(_))
    ));
}
