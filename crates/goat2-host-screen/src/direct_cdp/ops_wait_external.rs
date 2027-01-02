//! Live load-readiness verification for external (Chrome MV3 / Aside) tabs in `ops_wait.rs`.

use super::super::lifecycle::LifecycleError;
use super::super::tab::{OpError, TabHandle, TabLifecycleState, is_blank_url, is_error_url};
use super::Condition;
use serde_json::Value;
use std::time::Duration;
use tokio::time::Instant;

const EXTERNAL_GET_TAB_BUDGET: Duration = Duration::from_secs(2);
pub(super) const READY_STATE_PROBE_FN: &str = "(function () { return { readyState: String(document.readyState || ''), href: String(location.href || ''), title: String(document.title || '') }; })";

fn wants_load_readiness(condition: &Condition) -> bool {
    matches!(
        condition.load_state.as_deref(),
        Some("load" | "domContentLoaded" | "networkIdle" | "failed")
    )
}

fn without_fragment(url: &str) -> &str {
    url.split_once('#').map_or(url, |(page, _)| page)
}

pub(super) enum ExternalReadiness {
    Checked { dom_content_loaded: bool },
    Closed,
}

/// Checks `Page.getFrameTree` on an external tab to distinguish real pages from `chrome-error://`
/// network-error pages (which `chrome.tabs` reports as `status: "complete"` at the failed URL).
/// Fails closed (reverting unverified `loaded` to `loading`) when `Page.getFrameTree` errors.
async fn verify_frame_not_error(
    handle: &TabHandle,
    expected_gen: Option<u64>,
    mark_loaded_on_ok: bool,
) -> ExternalReadiness {
    match handle.cdp("Page.getFrameTree", serde_json::json!({})).await {
        Err(OpError::Closed) => ExternalReadiness::Closed,
        Ok(tree) => {
            let frame_url = tree
                .pointer("/frameTree/frame/url")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let unreachable_url = tree
                .pointer("/frameTree/frame/unreachableUrl")
                .and_then(Value::as_str)
                .filter(|u| !u.is_empty());
            if is_error_url(frame_url) || unreachable_url.is_some() {
                handle.with_tab(|t| {
                    if expected_gen.is_none() || Some(t.doc_generation) == expected_gen {
                        if let Some(failed_dest) = unreachable_url {
                            t.url = failed_dest.to_owned();
                        } else if is_blank_url(&t.url) && is_error_url(frame_url) {
                            t.url = frame_url.to_owned();
                        }
                        t.initial_requested_url = None;
                        t.nav_phase = "failed";
                        t.load_fired = true;
                        t.external_nav_verified = true;
                        t.paint_state.mark_unpainted();
                    }
                });
                return ExternalReadiness::Checked {
                    dom_content_loaded: false,
                };
            }
            if mark_loaded_on_ok {
                handle.with_tab(|t| {
                    if expected_gen.is_none() || Some(t.doc_generation) == expected_gen {
                        t.nav_phase = "loaded";
                        t.load_fired = true;
                        t.external_nav_verified = true;
                    }
                });
            }
            ExternalReadiness::Checked {
                dom_content_loaded: mark_loaded_on_ok,
            }
        }
        Err(_) => {
            handle.with_tab(|t| {
                if (expected_gen.is_none() || Some(t.doc_generation) == expected_gen)
                    && !t.external_nav_verified
                {
                    t.nav_phase = "loading";
                    t.load_fired = false;
                }
            });
            ExternalReadiness::Checked {
                dom_content_loaded: false,
            }
        }
    }
}

/// Verifies live readiness for an external tab when checking `loadState` (`load`, `domContentLoaded`,
/// or `networkIdle`) while `DetachedIdle`, unverified, or still awaiting initial navigation commit.
/// Prefers zero-attach `chrome.tabs.get` (`lifecycle().get_tab`) and falls back to an isolated-world
/// `document.readyState` + `location.href` probe when needed.
pub(super) async fn refresh_external_load_readiness(
    handle: &TabHandle,
    condition: &Condition,
) -> ExternalReadiness {
    if handle.external_tab_id.is_none() || !wants_load_readiness(condition) {
        return ExternalReadiness::Checked {
            dom_content_loaded: false,
        };
    }
    let Some((
        external_tab_id,
        lifecycle_state,
        nav_phase,
        verified,
        awaiting_commit,
        requested_blank,
        before_doc_gen,
        url,
    )) = handle.with_tab(|t| {
        (
            t.external_tab_id,
            t.lifecycle_state.clone(),
            t.nav_phase,
            t.external_nav_verified,
            t.awaiting_initial_commit(),
            t.initial_requested_url.as_deref().is_some_and(is_blank_url),
            t.doc_generation,
            t.url.clone(),
        )
    })
    else {
        return ExternalReadiness::Closed;
    };
    let Some(external_tab_id) = external_tab_id else {
        return ExternalReadiness::Checked {
            dom_content_loaded: false,
        };
    };
    if is_error_url(&url) {
        handle.with_tab(|t| {
            t.initial_requested_url = None;
            t.nav_phase = "failed";
            t.load_fired = true;
            t.external_nav_verified = true;
            t.paint_state.mark_unpainted();
        });
        return ExternalReadiness::Checked {
            dom_content_loaded: false,
        };
    }
    if nav_phase == "failed" {
        return ExternalReadiness::Checked {
            dom_content_loaded: false,
        };
    }
    if requested_blank && nav_phase == "loaded" && verified {
        return ExternalReadiness::Checked {
            dom_content_loaded: true,
        };
    }
    let needs_check = lifecycle_state == TabLifecycleState::DetachedIdle
        || !verified
        || nav_phase == "loading"
        || awaiting_commit;
    if !needs_check {
        return ExternalReadiness::Checked {
            dom_content_loaded: nav_phase == "loaded",
        };
    }

    let wants_dcl = condition.load_state.as_deref() == Some("domContentLoaded");
    let get_deadline = handle
        .deadline
        .min(Instant::now() + EXTERNAL_GET_TAB_BUDGET);
    match handle
        .browser
        .lifecycle()
        .get_tab(external_tab_id, get_deadline)
        .await
    {
        Err(LifecycleError::TabClosed) => return ExternalReadiness::Closed,
        Ok(Some(live)) => {
            let live_url = if live.url.trim().is_empty() {
                "about:blank"
            } else {
                live.url.as_str()
            };
            let live_pending = live
                .pending_url
                .as_deref()
                .is_some_and(|u| !is_blank_url(u));
            let Some((settled_complete, can_probe_dcl, check_frame_error)) = handle.with_tab(|t| {
                if t.doc_generation != before_doc_gen {
                    let needs_check = t.nav_phase == "loaded"
                        && !t.external_nav_verified
                        && !is_blank_url(&t.url);
                    return (t.nav_phase == "loaded", false, needs_check);
                }
                if is_error_url(live_url) {
                    t.url = live_url.to_owned();
                    if !live.title.is_empty() {
                        t.title = live.title.clone();
                    }
                    t.initial_requested_url = None;
                    t.nav_phase = "failed";
                    t.load_fired = true;
                    t.external_nav_verified = true;
                    t.paint_state.mark_unpainted();
                    return (false, false, false);
                }
                let same_address = without_fragment(live_url) == without_fragment(&t.url);
                if !is_blank_url(live_url) {
                    t.initial_requested_url = None;
                    if !same_address {
                        t.invalidate_external_document();
                    }
                    t.url = live_url.to_owned();
                }
                if !live.title.is_empty() {
                    t.title = live.title.clone();
                }
                t.paint_state
                    .update_external_flags(live.discarded, live.window_minimized);
                if t.awaiting_initial_commit() || (is_blank_url(&t.url) && live_pending) {
                    t.nav_phase = "loading";
                    t.load_fired = false;
                    t.external_nav_verified = false;
                    return (false, false, false);
                }
                match live.status.as_deref() {
                    Some("complete") => {
                        if t.nav_phase == "failed" && same_address {
                            t.load_fired = true;
                            t.external_nav_verified = true;
                            return (false, false, false);
                        }
                        if t.nav_phase == "loaded" && t.external_nav_verified && same_address {
                            return (true, false, false);
                        }
                        if is_blank_url(&t.url) {
                            t.nav_phase = "loaded";
                            t.load_fired = true;
                            t.external_nav_verified = true;
                            return (true, false, false);
                        }
                        // Hold `loaded` until `verify_frame_not_error` confirms non-error via CDP.
                        t.nav_phase = "loading";
                        t.load_fired = false;
                        t.external_nav_verified = false;
                        (true, false, true)
                    }
                    Some("loading") => {
                        t.nav_phase = "loading";
                        t.load_fired = false;
                        t.external_nav_verified = false;
                        (
                            false,
                            wants_dcl && !is_blank_url(&t.url) && !live_pending,
                            false,
                        )
                    }
                    Some("unloaded") => {
                        t.nav_phase = "idle";
                        t.load_fired = false;
                        t.external_nav_verified = false;
                        (false, false, false)
                    }
                    _ => (false, true, false),
                }
            }) else {
                return ExternalReadiness::Closed;
            };
            if settled_complete {
                if check_frame_error {
                    let after_gen = handle.with_tab(|t| t.doc_generation);
                    return verify_frame_not_error(handle, after_gen, true).await;
                }
                return ExternalReadiness::Checked {
                    dom_content_loaded: true,
                };
            }
            if !can_probe_dcl {
                return ExternalReadiness::Checked {
                    dom_content_loaded: false,
                };
            }
        }
        Ok(None) | Err(_) => {}
    }

    match handle.call_world(READY_STATE_PROBE_FN, &[]).await {
        Err(OpError::Closed) => ExternalReadiness::Closed,
        Err(_) => {
            verify_frame_not_error(
                handle,
                Some(before_doc_gen),
                nav_phase == "loaded" && !verified && !awaiting_commit,
            )
            .await
        }
        Ok(raw) => {
            let Some(ready_state) = raw
                .get("readyState")
                .and_then(Value::as_str)
                .filter(|s| !s.is_empty())
            else {
                handle.with_tab(|t| {
                    if t.doc_generation == before_doc_gen && !t.external_nav_verified {
                        t.nav_phase = "loading";
                        t.load_fired = false;
                    }
                });
                return ExternalReadiness::Checked {
                    dom_content_loaded: false,
                };
            };
            let href = raw.get("href").and_then(Value::as_str).unwrap_or_default();
            let title = raw.get("title").and_then(Value::as_str).unwrap_or_default();
            let Some(dcl) = handle.with_tab(|t| {
                if t.doc_generation != before_doc_gen {
                    return t.nav_phase == "loaded";
                }
                if is_error_url(href) {
                    t.url = href.to_owned();
                    t.initial_requested_url = None;
                    t.nav_phase = "failed";
                    t.load_fired = true;
                    t.external_nav_verified = true;
                    t.paint_state.mark_unpainted();
                    return false;
                }
                if (t.awaiting_initial_commit() && is_blank_url(href)) || href.trim().is_empty() {
                    t.nav_phase = "loading";
                    t.load_fired = false;
                    t.external_nav_verified = false;
                    return false;
                }
                if !is_blank_url(href) {
                    t.initial_requested_url = None;
                    if without_fragment(href) != without_fragment(&t.url) {
                        t.invalidate_external_document();
                    }
                    t.url = href.to_owned();
                }
                if !title.is_empty() {
                    t.title = title.to_owned();
                }
                match ready_state {
                    "complete" => {
                        t.nav_phase = "loaded";
                        t.load_fired = true;
                        t.external_nav_verified = true;
                        true
                    }
                    "interactive" => {
                        t.nav_phase = "loading";
                        t.load_fired = false;
                        t.external_nav_verified = false;
                        wants_dcl
                    }
                    _ => {
                        t.nav_phase = "loading";
                        t.load_fired = false;
                        t.external_nav_verified = false;
                        false
                    }
                }
            }) else {
                return ExternalReadiness::Closed;
            };
            ExternalReadiness::Checked {
                dom_content_loaded: dcl,
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use crate::direct_cdp::{
        browser::Browser,
        egress::AgentPolicy,
        events::handle_transport_event,
        lifecycle::{ExternalTabSummary as TabSum, LifecycleError as LcErr, TabLifecycleAdapter},
        paint_guard::PaintReadiness,
        port::{DirectCdpConfig, DirectCdpTabPort},
        test_support::browser_policy,
        transport::{CdpError, CdpTarget, CdpTransport, TransportEvent},
    };
    use async_trait::async_trait;
    use serde_json::{Value, json};
    use std::{
        collections::VecDeque,
        sync::{
            Arc, Mutex,
            atomic::{AtomicUsize, Ordering},
        },
        time::Duration,
    };
    use tokio::{sync::mpsc, time::Instant};

    const THR: &str = "thr-wait-ext";
    const TAB: &str = "chrome:11111111:42";
    type LcRes<T> = Result<T, LcErr>;
    type Reply = LcRes<Option<TabSum>>;

    struct Probe(Mutex<Option<Value>>, Mutex<Result<Value, String>>);

    #[async_trait]
    impl CdpTransport for Probe {
        async fn call(
            &self,
            _: &CdpTarget,
            m: &str,
            p: Value,
            _: Instant,
        ) -> Result<Value, CdpError> {
            Ok(match m {
                "Page.getFrameTree" => {
                    let f =
                        self.1
                            .lock()
                            .unwrap()
                            .clone()
                            .map_err(|message| CdpError::Protocol {
                                code: -32000,
                                message,
                            })?;
                    json!({"frameTree": {"frame": f}})
                }
                "Page.createIsolatedWorld" => json!({"executionContextId": 9}),
                "Network.getCookies" => json!({"cookies": []}),
                "Runtime.callFunctionOn" => {
                    let v = if p["functionDeclaration"]
                        .as_str()
                        .is_some_and(|s| s.contains("readyState"))
                    {
                        self.0.lock().unwrap().clone().unwrap_or(json!({}))
                    } else {
                        json!({"values": [], "complete": true})
                    };
                    json!({"result": {"value": v}})
                }
                _ => json!({}),
            })
        }
        fn is_closed(&self) -> bool {
            false
        }
        async fn close(&self) {}
    }

    struct Lc(Mutex<VecDeque<Reply>>, AtomicUsize);

    #[async_trait]
    impl TabLifecycleAdapter for Lc {
        async fn open_tab(&self, _: &str, _: &str, _: Instant) -> LcRes<TabSum> {
            Err(LcErr::Protocol("x".into()))
        }
        async fn list_tabs(&self, _: Instant) -> LcRes<Vec<TabSum>> {
            Ok(vec![])
        }
        async fn claim_user_tab(
            &self,
            _: &str,
            _: i64,
            _: Option<&str>,
            _: Option<&str>,
            _: Instant,
        ) -> LcRes<TabSum> {
            Err(LcErr::Protocol("x".into()))
        }
        async fn attach_tab(&self, id: i64, _: Instant) -> LcRes<CdpTarget> {
            Ok(CdpTarget::chrome_tab(id, None))
        }
        async fn detach_tab(&self, _: i64, _: Instant) -> LcRes<()> {
            Ok(())
        }
        async fn close_tab(&self, _: i64, _: Instant) -> LcRes<()> {
            Ok(())
        }
        async fn arm_download_guard(&self, _: i64, _: &str, _: u64, _: Instant) -> LcRes<()> {
            Ok(())
        }
        async fn notify_turn_ended(&self, _: &str, _: Instant) -> LcRes<()> {
            Ok(())
        }
        async fn sync_blocked_hosts(&self, _: &[String], _: Instant) -> LcRes<()> {
            Ok(())
        }
        async fn get_tab(&self, _: i64, _: Instant) -> Reply {
            self.1.fetch_add(1, Ordering::SeqCst);
            let mut q = self.0.lock().unwrap();
            if q.len() > 1 {
                q.pop_front().unwrap()
            } else {
                q.front().cloned().unwrap_or(Ok(None))
            }
        }
    }

    fn tab(id: i64, url: &str, pending: Option<&str>, status: Option<&str>) -> TabSum {
        TabSum {
            external_tab_id: id,
            window_id: 1,
            url: url.into(),
            pending_url: pending.map(str::to_owned),
            status: status.map(str::to_owned),
            window_minimized: Some(false),
            agent_owned: true,
            ..Default::default()
        }
    }

    fn upd(id: i64, url: &str, status: &str) -> TransportEvent {
        TransportEvent::TabUpdated {
            external_tab_id: id,
            url: Some(url.into()),
            title: None,
            status: Some(status.into()),
            discarded: false,
            minimized: Some(false),
        }
    }

    async fn setup(
        probe: Option<Value>,
        replies: Vec<Reply>,
    ) -> (Arc<Probe>, Arc<Lc>, Arc<Browser>, DirectCdpTabPort) {
        let tr = Arc::new(Probe(
            Mutex::new(probe),
            Mutex::new(Ok(json!({"id": "M1", "url": "https://slow.test/app"}))),
        ));
        let lc = Arc::new(Lc(Mutex::new(replies.into()), AtomicUsize::new(0)));
        let (_tx, rx) = mpsc::unbounded_channel();
        let pol = Arc::new(|| AgentPolicy {
            agent_access: true,
            ..AgentPolicy::default()
        });
        let br = Browser::from_external_transport(
            tr.clone(),
            lc.clone(),
            rx,
            pol,
            false,
            "chrome".into(),
            (8, 32),
        );
        br.shutdown().await;
        let port = DirectCdpTabPort::from_browser(
            br.clone(),
            DirectCdpConfig::for_host(None, None),
            browser_policy(1, &[]),
        )
        .await;
        (tr, lc, br, port)
    }

    fn reg_loading(br: &Browser, tid: &str, id: i64, req: &str) {
        let s = tab(id, "about:blank", Some(req), Some("loading"));
        br.register_external_tab(THR, tid.into(), &s, Some(req), true)
            .unwrap();
    }

    async fn op(p: &DirectCdpTabPort, tid: &str, name: &str, s: &str, ms: Option<u64>) -> Value {
        let mut req = json!({"tabRef": {"threadId": THR, "tabId": tid, "generation": 1}, "condition": {"loadState": s}});
        if let Some(t) = ms {
            req["timeoutMs"] = json!(t);
        }
        let map = req.as_object().cloned().unwrap();
        let d = Instant::now() + Duration::from_secs(5);
        p.dispatch_for_test(THR, name, "r", &map, d).await["value"].clone()
    }

    #[tokio::test]
    async fn slow_external_open_waits_for_non_blank_commit_and_reconciles_early_update() {
        let u = "https://slow.test/app";
        let (_, lc, br, port) = setup(
            None,
            vec![
                Ok(Some(tab(42, "about:blank", Some(u), Some("loading")))),
                Ok(Some(tab(42, u, None, Some("loading")))),
                Ok(Some(tab(42, u, None, Some("complete")))),
            ],
        )
        .await;
        reg_loading(&br, TAB, 42, u);
        let init_st = br.with_tab(TAB, |t| {
            (t.nav_phase, t.load_fired, t.paint_state.readiness)
        });
        assert_eq!(init_st, Some(("loading", false, PaintReadiness::Unpainted)));

        // Pre-navigation `about:blank` completion must not resolve a non-blank openTab.
        handle_transport_event(&br, upd(42, "about:blank", "complete"));
        assert_eq!(
            br.with_tab(TAB, |t| (t.nav_phase, t.load_fired)),
            Some(("loading", false))
        );

        let w = op(&port, TAB, "wait_for", "load", Some(2000)).await;
        assert_eq!(
            (&w["status"], &w["navPhase"], &w["url"]),
            (&json!("met"), &json!("loaded"), &json!(u))
        );
        assert!(lc.1.load(Ordering::SeqCst) >= 3);

        let fast = "https://fast.test/done";
        handle_transport_event(&br, upd(88, fast, "complete"));
        reg_loading(&br, "chrome:11111111:88", 88, fast);
        let rec = br.with_tab("chrome:11111111:88", |t| {
            (t.url.clone(), t.nav_phase, t.load_fired)
        });
        assert_eq!(rec, Some((fast.into(), "loaded", true)));
    }

    #[tokio::test]
    async fn explicit_about_blank_resolves_immediately_and_chrome_error_or_ready_state_probe_works()
    {
        let broken = "https://broken.invalid/";
        let (tr1, lc, br, port) = setup(
            None,
            vec![Ok(Some(tab(43, broken, None, Some("complete"))))],
        )
        .await;
        let blank = tab(42, "about:blank", None, Some("complete"));
        br.register_external_tab(THR, TAB.into(), &blank, Some("about:blank"), true)
            .unwrap();
        let b = op(&port, TAB, "wait_for", "load", Some(500)).await;
        assert_eq!(
            (&b["status"], &b["url"], lc.1.load(Ordering::SeqCst)),
            (&json!("met"), &json!("about:blank"), 0)
        );

        *tr1.1.lock().unwrap() = Ok(
            json!({"id": "M1", "url": "chrome-error://chromewebdata/", "unreachableUrl": broken}),
        );
        let bid = "chrome:11111111:43";
        reg_loading(&br, bid, 43, broken);
        // Event-first `tab.updated(complete)` on a failed URL must still verify via `getFrameTree`.
        handle_transport_event(&br, upd(43, broken, "complete"));
        let on_load = op(&port, bid, "verify_state", "load", None).await;
        assert_eq!(
            (&on_load["met"], &on_load["navPhase"]),
            (&json!(false), &json!("failed"))
        );
        // CDP `frameNavigated` with `unreachableUrl` followed by `tab.updated(complete)` stays failed,
        // then a subsequent healthy `frameNavigated` + `loadEventFired` clears `failed` to `loaded`.
        let cdp_ev = |m: &str, p: Value| TransportEvent::Cdp {
            target: CdpTarget::chrome_tab(43, None),
            method: m.into(),
            params: p,
        };
        handle_transport_event(
            &br,
            cdp_ev(
                "Page.frameNavigated",
                json!({"frame": {"id": "M1", "loaderId": "L1", "url": "chrome-error://chromewebdata/", "unreachableUrl": broken}}),
            ),
        );
        handle_transport_event(&br, upd(43, broken, "complete"));
        assert_eq!(
            op(&port, bid, "verify_state", "failed", None).await["met"],
            true
        );
        handle_transport_event(
            &br,
            cdp_ev(
                "Page.frameNavigated",
                json!({"frame": {"id": "M1", "loaderId": "L2", "url": "https://ok.test/"}}),
            ),
        );
        handle_transport_event(&br, cdp_ev("Page.loadEventFired", json!({})));
        assert_eq!(
            br.with_tab(bid, |t| (t.nav_phase, t.load_fired)),
            Some(("loaded", true))
        );
        // `Page.getFrameTree` errors must fail closed instead of declaring unverified `complete` loaded.
        *tr1.1.lock().unwrap() = Err("attach_failed".into());
        let fid = "chrome:11111111:44";
        br.register_external_tab(
            THR,
            fid.into(),
            &tab(44, "https://flaky.test/", None, Some("complete")),
            Some("https://flaky.test/"),
            true,
        )
        .unwrap();
        let on_err = op(&port, fid, "verify_state", "load", None).await;
        assert_eq!(
            (&on_err["met"], &on_err["navPhase"]),
            (&json!(false), &json!("loading"))
        );

        let app = "https://app.test/view";
        let p_int = json!({"readyState": "interactive", "href": app, "title": "App"});
        let (tr, _, br2, p2) = setup(Some(p_int), vec![Ok(None)]).await;
        reg_loading(&br2, TAB, 42, app);
        assert_eq!(
            op(&p2, TAB, "verify_state", "load", None).await["met"],
            false
        );
        assert_eq!(
            op(&p2, TAB, "verify_state", "domContentLoaded", None).await["met"],
            true
        );
        *tr.0.lock().unwrap() =
            Some(json!({"readyState": "complete", "href": app, "title": "App"}));
        assert_eq!(
            op(&p2, TAB, "verify_state", "load", None).await["met"],
            true
        );
    }
}
