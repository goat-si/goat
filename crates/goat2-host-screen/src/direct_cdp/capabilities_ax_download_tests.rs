//! Fail-first tests for P1 capabilities:
//! exact 64-bit integer DOM string value on `<input type="number|range">` (`spinbutton`/`slider`),
//! safe Unicode NFC <= 240 UTF-8 byte extension-preserving download filename sanitizer with Windows
//! reserved device name prefixing, bounded AX formatting (`limit` node cap), completed eval timer
//! cleanup, and leak-free OOPIF detach.

use super::ax_format::{
    AxFormatOptions, EvalTimerRegistry, apply_exact_numeric_values, format_ax_tree_bounded,
};
use super::browser::{Browser, SessionRole};
use super::download_filename::{MAX_DOWNLOAD_FILENAME_BYTES, sanitize_download_filename};
use super::egress::AgentPolicy;
use super::guard::LoopbackGrants;
use super::lifecycle::HeadlessChromiumLifecycle;
use super::redact::{ObserveLimits, finalize_observation};
use super::socks::{EgressProxy, ProxyConfig};
use super::stability::cleanup_detached_oopif;
use super::tab::{Context, Controller, TabEntry, TabLifecycleState};
use super::transport::{CdpError, CdpTarget, CdpTransport};
use async_trait::async_trait;
use serde_json::{Value, json};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::{Notify, mpsc};
use tokio::time::Instant;

#[test]
fn spinbutton_and_slider_preserve_exact_64bit_integer_dom_string_value() {
    let exact_i64 = "9007199254740993";
    let huge_int = "1234567890123456789";

    let mut ax = json!({
        "nodes": [
            {
                "nodeId": "1",
                "backendDOMNodeId": 101,
                "role": {"type": "role", "value": "spinbutton"},
                "name": {"type": "computedString", "value": "Order ID"},
                "value": {"type": "number", "value": 9007199254740992.0}
            },
            {
                "nodeId": "2",
                "backendDOMNodeId": 102,
                "role": {"type": "role", "value": "slider"},
                "name": {"type": "computedString", "value": "Big Range"},
                "value": {"type": "number", "value": 1.2345679e18}
            }
        ]
    });
    let mut dom_vals = HashMap::new();
    dom_vals.insert(101u64, exact_i64.to_owned());
    dom_vals.insert(102u64, huge_int.to_owned());

    apply_exact_numeric_values(&mut ax, &dom_vals);
    assert_eq!(ax["nodes"][0]["value"]["value"], json!(exact_i64));
    assert_eq!(ax["nodes"][1]["value"]["value"], json!(huge_int));

    // Also verify finalize_observation preserves exact field.value for number/range inputs.
    let raw = json!({
        "url": "https://example.org/",
        "title": "Numbers",
        "ref": {"threadId": "t", "tabId": "tab-1", "generation": 1},
        "surfaceGeneration": 1,
        "frames": [{"frameId": "main", "parentFrameId": null, "url": "https://example.org/"}],
        "elements": [{
            "frameId": "main",
            "backendNodeId": 101,
            "role": "spinbutton",
            "name": "Account Sequence",
            "field": {"kind": "number", "filled": true, "value": exact_i64}
        }]
    });
    let (obs, _) = finalize_observation(&raw, &ObserveLimits::default(), &Default::default());
    assert_eq!(obs["elements"][0]["field"]["value"], json!(exact_i64));
}

#[test]
fn download_filename_sanitizer_enforces_nfc_240b_cjk_and_windows_reserved_names() {
    // 1. Windows reserved device names (bare & with extensions, case-insensitive) prefixed with `_`.
    for (input, expected) in [
        ("CON", "_CON"),
        ("nul.txt", "_nul.txt"),
        ("PRN.tar.gz", "_PRN.tar.gz"),
        ("aux.pdf", "_aux.pdf"),
        ("COM1.csv", "_COM1.csv"),
        ("lpt9.json", "_lpt9.json"),
        ("CON. . .", "_CON"),
    ] {
        assert_eq!(sanitize_download_filename(input), expected, "input={input}");
    }

    // 2. Unicode NFC normalization (NFD "e\u{0301}" -> NFC "\u{00E9}").
    let nfd = "cafe\u{0301}.pdf";
    let normalized = sanitize_download_filename(nfd);
    assert_eq!(normalized, "caf\u{00E9}.pdf");

    // 3. > 240 UTF-8 byte CJK filename truncated on valid char boundaries preserving extension.
    let long_cjk = format!("{}.pdf", "한".repeat(120)); // 360 bytes + 4 bytes
    let safe = sanitize_download_filename(&long_cjk);
    assert!(
        safe.len() <= MAX_DOWNLOAD_FILENAME_BYTES,
        "must be <= 240 UTF-8 bytes, got {}",
        safe.len()
    );
    assert!(
        safe.ends_with(".pdf"),
        "extension must be preserved: {safe}"
    );

    // 4. Path traversal & control/bidi chars stripped.
    let traversal = "../../etc/\u{202E}passwd\x00.txt";
    let clean = sanitize_download_filename(traversal);
    assert!(!clean.contains("..") && !clean.contains('/') && !clean.contains('\0'));
    assert!(!clean.contains('\u{202E}'));
    assert!(clean.ends_with(".txt"));
}

#[test]
fn bounded_ax_formatting_enforces_limit_node_cap_and_handles_cycles() {
    let nodes: Vec<Value> = (1..=20)
        .map(|i| {
            json!({
                "nodeId": format!("n{i}"),
                "role": {"type": "role", "value": "button"},
                "name": {"type": "computedString", "value": format!("Btn {i}")},
                "childIds": if i < 20 { json!([format!("n{}", i + 1)]) } else { json!(["n1"]) }
            })
        })
        .collect();
    let ax = json!({"nodes": nodes});
    let formatted = format_ax_tree_bounded(
        &ax,
        &AxFormatOptions {
            limit: 5,
            max_depth: 32,
        },
    );
    assert_eq!(formatted.node_count, 5);
    assert_eq!(formatted.lines.len(), 5);
    assert!(formatted.truncated);
    assert!(formatted.omitted_count >= 15);

    // P1 #9: max_depth MUST prune deep subtrees (never re-emitting them at depth 0) AND redact protected nodes.
    let deep_and_secret = json!({
        "nodes": [
            {
                "nodeId": "r",
                "role": {"type": "role", "value": "textbox"},
                "name": {"type": "computedString", "value": "Password"},
                "value": {"type": "string", "value": "hunter2"},
                "properties": [{"name": "protected", "value": {"type": "boolean", "value": true}}],
                "childIds": ["c1"]
            },
            {
                "nodeId": "c1",
                "role": {"type": "role", "value": "generic"},
                "name": {"type": "computedString", "value": "depth-1"},
                "childIds": ["c2"]
            },
            {
                "nodeId": "c2",
                "role": {"type": "role", "value": "text"},
                "name": {"type": "computedString", "value": "too-deep-node"}
            }
        ]
    });
    let pruned = format_ax_tree_bounded(
        &deep_and_secret,
        &AxFormatOptions {
            limit: 20,
            max_depth: 1,
        },
    );
    assert_eq!(pruned.node_count, 2);
    assert_eq!(pruned.omitted_count, 1);
    assert!(pruned.truncated);
    assert!(
        !pruned.lines.join("\n").contains("too-deep-node"),
        "depth-pruned node must not be emitted at depth 0"
    );
    assert!(
        !pruned.lines.join("\n").contains("hunter2")
            && pruned.lines[0].contains(super::redact::FIXED_PASSWORD_MASK),
        "protected AX node value must be masked in formatted output: {:?}",
        pruned.lines
    );
}

#[tokio::test]
async fn completed_eval_timers_are_cleaned_up_in_rust_and_js() {
    let mut reg = EvalTimerRegistry::default();
    let id1 = reg.register(tokio::spawn(async {
        std::future::pending::<()>().await;
    }));
    let id2 = reg.register(tokio::spawn(async {
        std::future::pending::<()>().await;
    }));
    assert_eq!(reg.active_count(), 2);
    reg.complete(id1);
    assert_eq!(reg.active_count(), 1);
    reg.cancel_all();
    assert_eq!(reg.active_count(), 0);
    let _ = id2;

    // Also verify JS page_wait & page_witness track and cancel scheduled timers on finish.
    assert!(
        super::scripts::PAGE_WAIT_FN.contains("cancelAnimationFrame"),
        "page_wait.js must cancel pending rAF on finish"
    );
    assert!(
        super::scripts::PAGE_WITNESS_FN.contains("clearTimeout"),
        "page_witness.js must clear pending settle timer on finish"
    );
}

struct DummyTransport;

#[async_trait]
impl CdpTransport for DummyTransport {
    async fn call(
        &self,
        _target: &CdpTarget,
        _method: &str,
        _params: Value,
        _deadline: Instant,
    ) -> Result<Value, CdpError> {
        Ok(json!({}))
    }
    fn is_closed(&self) -> bool {
        false
    }
    async fn close(&self) {}
}

#[tokio::test]
async fn leak_free_oopif_detach_cleans_sessions_frame_sessions_and_frames() {
    let transport = Arc::new(DummyTransport);
    let policy = Arc::new(|| AgentPolicy {
        agent_access: true,
        blocked_hosts: Vec::new(),
        capture_redaction: None,
    });
    let lifecycle = Arc::new(HeadlessChromiumLifecycle::new(transport.clone()));
    let (_tx, rx) = mpsc::unbounded_channel();
    let browser = Browser::from_external_transport(
        transport,
        lifecycle,
        rx,
        policy.clone(),
        true,
        "lf".to_owned(),
        (8, 32),
    );
    let proxy = EgressProxy::start(ProxyConfig {
        allow_loopback: true,
        authorize_loopback: None,
        policy,
        lookup: None,
    })
    .await
    .unwrap();
    let ctx = Arc::new(Context {
        id: "ctx-1".to_owned(),
        thread_key: "thread-1".to_owned(),
        ephemeral: false,
        grants: LoopbackGrants::default(),
        _proxy: Some(proxy),
    });
    let mut state = browser.state.lock().unwrap();
    state
        .frames
        .navigated("main-1", "https://example.org/", None);
    state
        .frames
        .navigated("oopif-1", "https://child.example/", Some("main-1"));
    state.frames.navigated(
        "oopif-nested",
        "https://grandchild.example/",
        Some("oopif-1"),
    );
    state
        .sessions
        .insert("sess-main".to_owned(), SessionRole::Tab("tab-1".to_owned()));
    state.sessions.insert(
        "sess-oopif-1".to_owned(),
        SessionRole::Child {
            tab: Some("tab-1".to_owned()),
            context: Some("ctx-1".to_owned()),
            worker_url: None,
        },
    );
    state.sessions.insert(
        "sess-oopif-nested".to_owned(),
        SessionRole::Child {
            tab: Some("tab-1".to_owned()),
            context: Some("ctx-1".to_owned()),
            worker_url: None,
        },
    );
    let mut frame_sessions = HashMap::new();
    frame_sessions.insert("oopif-1".to_owned(), "sess-oopif-1".to_owned());
    frame_sessions.insert("oopif-nested".to_owned(), "sess-oopif-nested".to_owned());
    state.tabs.insert(
        "tab-1".to_owned(),
        TabEntry {
            tab_id: "tab-1".to_owned(),
            thread_key: "thread-1".to_owned(),
            generation: 1,
            target_id: "tgt-1".to_owned(),
            session_id: "sess-main".to_owned(),
            external_tab_id: None,
            agent_owned: true,
            lifecycle_state: TabLifecycleState::Attached,
            must_look_again: false,
            frame_sessions,
            main_frame_id: "main-1".to_owned(),
            context: ctx,
            url: "https://example.org/".to_owned(),
            title: String::new(),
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
            seen_secrets: Vec::new(),
            seen_overflow: false,
            sweep: (false, false),
            needs_fresh_observe: false,
            unknown_effect: false,
            kept: None,
            dialog: None,
            dialog_seq: 0,
            emulation: None,
            world: None,
            pierced_closed_nodes: Default::default(),
            oopif: Default::default(),
            pending_file_chooser: None,
            screenshot_scale: None,
            op_lock: Arc::new(tokio::sync::Mutex::new(())),
            paint_state: Default::default(),
            changed: Arc::new(Notify::new()),
            load_fired: true,
        },
    );

    cleanup_detached_oopif(&mut state, Some("sess-oopif-1"), None, None);
    assert!(!state.sessions.contains_key("sess-oopif-1"));
    assert!(
        !state.sessions.contains_key("sess-oopif-nested"),
        "nested child OOPIF session must be cleaned up (P1 #8)"
    );
    assert!(
        !state.tabs["tab-1"].frame_sessions.contains_key("oopif-1")
            && !state.tabs["tab-1"]
                .frame_sessions
                .contains_key("oopif-nested"),
        "frame_sessions must remove detached OOPIF and nested child OOPIFs"
    );
    assert!(
        !state.frames.url.contains_key("oopif-1") && !state.frames.url.contains_key("oopif-nested"),
        "frames table must remove detached OOPIF and its nested children"
    );
    assert!(
        state.frames.url.contains_key("main-1"),
        "main frame must remain intact"
    );
}
