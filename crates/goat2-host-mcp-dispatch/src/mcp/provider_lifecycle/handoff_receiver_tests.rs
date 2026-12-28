//! provider.login with handoff "aside" for a sign-in on another machine whose page comes back to a loopback address: this
//! machine takes the callback and sends it on, once.

use std::net::TcpListener as StdListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::Duration;

use goat2_contracts::ProviderAuthState;
use goat2_engine_api::vault_fence::{FenceDecision, FixedFence, fence_for_this_thread};
use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
use tokio::net::TcpStream;

use super::handoff_driver::HANDOFF_SESSION_TTL_MS;
use super::handoff_receiver::use_clock;
use super::page_wait_tests::{Here, PATIENCE, THERE, There, ok, refused, state};
use super::*;

/// page_wait_tests::ok refuses every answer that shows a part of one of these.
const STATE: &str = "SECRET-STATE-1";
const CODE: &str = "SECRET-STATE-CODE";

fn free_port() -> u16 {
    let free = StdListener::bind("127.0.0.1:0").unwrap();
    free.local_addr().unwrap().port()
}

fn is_free(port: u16) -> bool {
    StdListener::bind(("127.0.0.1", port)).is_ok()
}

/// A sign-in that waits for its page to come back to port.
fn waiting(flow: &str, port: u16) -> ProviderAuthState {
    let page = format!(
        "https://auth.openai.com/oauth/authorize?redirect_uri=http%3A%2F%2F127.0.0.1%3A{port}%2Fcb&state={STATE}{port}"
    );
    let mut state = state(flow, "waiting", Some(&page));
    let shown = json!({"type": "browser", "id": "i", "url": page, "requiresConsent": false, "acceptsCallback": true});
    state.interaction = Some(Some(serde_json::from_value(shown).unwrap()));
    state
}

async fn machines() -> (Here, There) {
    let here = Here::new(state("unused", "starting", None)).await;
    let there = There::new(state("f", "starting", None));
    here.host.set_peer_dialer(Arc::new(there.clone()));
    (here, there)
}

/// Opens the page of a sign-in there. Another test can take the port first, so it tries a few.
async fn opened(here: &Here, there: &There, flow: &str) -> (u16, Value) {
    let mut shown = Value::Null;
    for _ in 0..5 {
        let port = free_port();
        there.shows(waiting(flow, port));
        shown = ok(here.login(Some(THERE))).await;
        assert_eq!(shown["browserOpened"], true, "{shown}");
        if shown["callbackHandoff"] == json!({"outcome": "listening"}) {
            return (port, shown);
        }
    }
    panic!("nothing listens for the callback: {shown}");
}

/// The browser follows the page back to port. None if nothing listens there.
async fn comes_back(port: u16) -> Option<String> {
    comes_back_with(port, "").await
}

/// [comes_back] with a suffix that the page added to the state.
async fn comes_back_with(port: u16, suffix: &str) -> Option<String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).await.ok()?;
    let get = format!(
        "GET /cb?code={CODE}&state={STATE}{port}{suffix} HTTP/1.1\r\nHost: 127.0.0.1:{port}\r\n\r\n"
    );
    stream.write_all(get.as_bytes()).await.ok()?;
    let mut page = String::new();
    let read = stream.read_to_string(&mut page);
    tokio::time::timeout(PATIENCE, read).await.ok()?.ok()?;
    assert!(!page.contains("SECRET-STATE"), "{page}");
    Some(page)
}

/// Nothing takes this callback any more. Another test can have the port by now, and its listener refuses the state.
async fn is_closed(port: u16) -> bool {
    !comes_back(port)
        .await
        .is_some_and(|page| page.contains("200 OK"))
}

async fn until(what: &str, mut is: impl FnMut() -> bool) {
    let reached = async {
        while !is() {
            tokio::time::sleep(Duration::from_millis(5)).await; // discipline-allow: test-fixed-sleep polling step of a bounded wait
        }
    };
    let reached = tokio::time::timeout(PATIENCE, reached).await;
    assert!(reached.is_ok(), "{what}");
}

fn on_there(extra: Value) -> Value {
    let mut args = json!({
        "instanceId": "codex", "host": THERE, "clientRequestId": uuid::Uuid::new_v4().to_string(),
    });
    for (key, value) in extra.as_object().unwrap() {
        args[key] = value.clone();
    }
    args
}

async fn status(here: &Here) -> Value {
    ok(here.call("provider.login", on_there(json!({"action": "status"})))).await
}

#[tokio::test]
async fn the_callback_of_another_machines_page_is_taken_here_and_sent_on_once() {
    let (here, there) = machines().await;
    let (port, shown) = opened(&here, &there, "f").await;
    assert!(
        shown["message"].as_str().unwrap().contains("2 minutes"),
        "{shown}"
    );
    assert_eq!(
        status(&here).await["callbackHandoff"]["outcome"],
        "listening"
    );

    let page = comes_back(port).await.expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert!(page.contains("Cache-Control: no-store\r\n"), "{page}");
    let sent = there.callbacks.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["flowId"], "f");
    assert_eq!(sent[0]["instanceId"], "codex");
    let url = format!("http://127.0.0.1:{port}/cb?code={CODE}&state={STATE}{port}");
    assert_eq!(sent[0]["callbackUrl"], url);
    assert_eq!(
        status(&here).await["callbackHandoff"],
        json!({"outcome": "accepted"})
    );
    assert!(is_closed(port).await, "the listener is closed");
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_dropped_call_a_cancel_and_the_end_of_the_run_do_not_stop_a_delivery() {
    let (here, there) = machines().await;
    // Aside is still starting when the page comes back, so the listener was there before it.
    here.aside.then(
        "while :; do sleep 1; done",
        ":again\r\nping -n 2 127.0.0.1 >nul\r\ngoto again",
    );
    let port = free_port();
    there.shows(waiting("f", port));
    let call = here.login(Some(THERE));
    until("Aside is started", || here.aside.starts() == 1).await;
    let answer = there.answers.clone().lock_owned().await;
    let page = tokio::spawn(comes_back(port));
    until("the callback is sent on", || {
        there.callbacks.lock().unwrap().len() == 1
    })
    .await;

    call.abort();
    assert!(call.await.unwrap_err().is_cancelled());
    let cancel = json!({"action": "cancel", "flowId": "f"});
    ok(here.call("provider.login", on_there(cancel))).await;
    assert_eq!(
        status(&here).await["callbackHandoff"]["outcome"],
        "delivering"
    );
    here.end_run();
    drop(answer);
    let page = page.await.unwrap().expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert_eq!(
        status(&here).await["callbackHandoff"]["outcome"],
        "accepted"
    );
    assert_eq!(there.callbacks.lock().unwrap().len(), 1);
    here.host.shutdown().await;
}

#[tokio::test]
async fn every_way_a_sign_in_takes_its_callback_is_served() {
    let (here, there) = machines().await;
    let terminal = json!({"type": "terminal", "id": "t", "output": "", "acceptsCallback": true});
    let code = json!({"type": "credentials", "id": "c", "fields": [{"name": "code", "label": "Code", "secret": true}]});
    for (flow, interaction, suffix) in [
        ("t", terminal, ""),
        ("c", code, ""),
        ("s", Value::Null, "_ls"),
    ] {
        let mut listens = None;
        for _ in 0..5 {
            let port = free_port();
            let mut state = waiting(flow, port);
            if !interaction.is_null() {
                state.interaction =
                    Some(Some(serde_json::from_value(interaction.clone()).unwrap()));
            }
            there.shows(state);
            let shown = ok(here.login(Some(THERE))).await;
            if shown["callbackHandoff"]["outcome"] == "listening" {
                listens = Some(port);
                break;
            }
        }
        let port = listens.expect("nothing listens");
        let page = comes_back_with(port, suffix)
            .await
            .expect("nothing listens");
        assert!(page.starts_with("HTTP/1.1 200 OK"), "{flow}: {page}");
        let sent = there.callbacks.lock().unwrap().pop().unwrap();
        assert_eq!(sent["flowId"], flow);
        if flow == "c" {
            assert_eq!(sent["interactionId"], "c");
            assert_eq!(sent["response"]["values"], json!({"code": CODE}));
        } else {
            let url = sent["callbackUrl"].as_str().unwrap();
            assert!(url.ends_with(&format!("{port}{suffix}")), "{flow}");
        }
    }
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_callback_for_a_machine_that_is_away_is_not_said_to_be_sent() {
    let (here, there) = machines().await;
    let (port, _) = opened(&here, &there, "f").await;
    *there.away.lock().unwrap() = true;
    let page = comes_back(port).await.expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 503"), "{page}");
    *there.away.lock().unwrap() = false;
    let shown = status(&here).await;
    let away = json!({"outcome": "rejected", "reason": "host_unreachable"});
    assert_eq!(shown["callbackHandoff"], away, "{shown}");
    assert!(there.callbacks.lock().unwrap().is_empty());
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_sign_in_that_ended_elsewhere_closes_the_listener() {
    let (here, there) = machines().await;
    let (port, _) = opened(&here, &there, "f").await;
    there.shows(state("f", "cancelled", None));
    assert!(status(&here).await.get("callbackHandoff").is_none());
    until("the listener is closed", || is_free(port)).await;
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_lost_answer_is_an_unknown_outcome_and_the_callback_is_not_sent_again() {
    let (here, there) = machines().await;
    *there.lost.lock().unwrap() = true;
    let (port, _) = opened(&here, &there, "f").await;
    let page = comes_back(port).await.expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 202 Accepted"), "{page}");
    let shown = status(&here).await;
    assert_eq!(
        shown["callbackHandoff"],
        json!({"outcome": "unknownOutcome"})
    );
    assert!(
        shown["message"]
            .as_str()
            .unwrap()
            .contains("not sent again"),
        "{shown}"
    );

    // The used callback is a replay for the next start, which neither opens the page nor listens.
    let starts = here.aside.starts();
    let shown = ok(here.login(Some(THERE))).await;
    let replayed = json!({"outcome": "rejected", "reason": "replayed"});
    assert_eq!(shown["callbackHandoff"], replayed, "{shown}");
    assert_eq!(shown["browserOpened"], false);
    assert_eq!(here.aside.starts(), starts);
    assert!(is_closed(port).await);
    assert_eq!(there.callbacks.lock().unwrap().len(), 1);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_page_that_comes_back_too_late_finds_nobody_until_it_is_opened_again() {
    let (here, there) = machines().await;
    let now = Arc::new(AtomicU64::new(1_000));
    let clock = Arc::clone(&now);
    use_clock(&here.host, Arc::new(move || clock.load(Ordering::SeqCst)));
    let (port, _) = opened(&here, &there, "f").await;
    now.fetch_add(HANDOFF_SESSION_TTL_MS, Ordering::SeqCst);
    // The listener reads the time when something wakes it.
    drop(TcpStream::connect(("127.0.0.1", port)).await.unwrap());
    until("the listener is closed", || is_free(port)).await;
    assert!(is_closed(port).await);
    let shown = status(&here).await;
    assert_eq!(shown["callbackHandoff"], json!({"outcome": "expired"}));
    assert!(there.callbacks.lock().unwrap().is_empty());

    let (port, _) = opened(&here, &there, "f").await;
    let page = comes_back(port).await.expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 200 OK"), "{page}");
    assert_eq!(there.callbacks.lock().unwrap().len(), 1);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_vault_fence_that_came_on_keeps_the_callback_here() {
    let (here, there) = machines().await;
    let (port, _) = opened(&here, &there, "f").await;
    let on = fence_for_this_thread(FixedFence::new(FenceDecision::Plain).shared());
    let page = comes_back(port).await.expect("nothing listens");
    assert!(page.starts_with("HTTP/1.1 400"), "{page}");
    drop(on);
    assert!(there.callbacks.lock().unwrap().is_empty());
    let refused = json!({"outcome": "rejected", "reason": "sink_rejected"});
    assert_eq!(status(&here).await["callbackHandoff"], refused);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_taken_port_is_said_and_the_page_still_opens() {
    let (here, there) = machines().await;
    let taken = StdListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    there.shows(waiting("f", port));
    let shown = ok(here.login(Some(THERE))).await;
    assert_eq!(shown["callbackHandoff"], json!({"outcome": "unavailable"}));
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(here.aside.starts(), 1);
    assert_eq!(
        status(&here).await["callbackHandoff"]["outcome"],
        "unavailable"
    );
    drop(taken);
    // Nothing was used up, so the next start listens.
    opened(&here, &there, "f").await;
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_sign_in_on_this_machine_is_left_to_its_own_provider() {
    let (here, there) = machines().await;
    opened(&here, &there, "f").await;
    here.host.shutdown().await;

    // The same page of an account here.
    let port = free_port();
    let here = Here::new(waiting("f", port)).await;
    let shown = ok(here.login(None)).await;
    assert_eq!(shown["browserOpened"], true, "{shown}");
    assert_eq!(shown["acceptsCallback"], true);
    assert!(shown.get("callbackHandoff").is_none(), "{shown}");
    assert!(is_closed(port).await);
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_cancel_a_sign_out_and_a_newer_sign_in_close_the_listener() {
    let (here, there) = machines().await;
    for path in ["provider.login", "provider.logout"] {
        let flow = path.replace('.', "-");
        let (port, _) = opened(&here, &there, &flow).await;
        let args = match path {
            "provider.login" => on_there(json!({"action": "cancel", "flowId": flow})),
            _ => on_there(json!({})),
        };
        // It closes before the other machine is asked, which here is too old for a sign-out.
        here.call(path, args).await.unwrap();
        until("the listener is closed", || is_free(port)).await;
        assert!(status(&here).await.get("callbackHandoff").is_none());
    }
    let (older, _) = opened(&here, &there, "older").await;
    let (newer, _) = opened(&here, &there, "newer").await;
    assert!(is_closed(older).await);
    assert!(comes_back(newer).await.unwrap().contains("200 OK"));
    let sent = there.callbacks.lock().unwrap().clone();
    assert_eq!(sent.len(), 1);
    assert_eq!(sent[0]["flowId"], "newer");
    here.host.shutdown().await;
}

#[tokio::test]
async fn a_failed_aside_closes_only_a_listener_that_no_page_uses() {
    let (here, there) = machines().await;
    let (port, _) = opened(&here, &there, "f").await;
    here.aside.then("exit 1", "exit /b 1");
    let error = refused(here.login(Some(THERE))).await;
    assert_eq!(error.reason, "aside_handoff_failed", "{error:?}");
    // The page of the first start is still open.
    assert!(comes_back(port).await.unwrap().contains("200 OK"));

    let port = free_port();
    there.shows(waiting("next", port));
    let error = refused(here.login(Some(THERE))).await;
    assert_eq!(error.reason, "aside_handoff_failed", "{error:?}");
    until("the listener is closed", || is_free(port)).await;
    here.host.shutdown().await;
}
