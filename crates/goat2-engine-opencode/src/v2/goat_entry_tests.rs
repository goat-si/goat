//! `apps/engine-helper/test/withdraw-memory.test.ts` "OpenCode 2 writes the replacement again when an
//! aborted earlier write lands after it": a server that keeps applying a write the client gave up on.

use std::sync::{Arc, Mutex};
use std::time::Duration;

use axum::extract::{Path, State};
use axum::http::StatusCode;
use axum::routing::put;
use serde_json::Value;

use super::*;
use crate::runtime::http::Http;
use crate::v2::session::api::Api;
use crate::v2::timing::{Cancelled, Signal};

#[derive(Default)]
struct Server {
    /// Each write: its value and the latch that applies it.
    puts: Vec<(String, Signal)>,
    /// What the server keeps.
    value: String,
    /// How many writes the server applied so far.
    applied: usize,
}

type Shared = Arc<Mutex<Server>>;

async fn put_entry(
    State(state): State<Shared>,
    Path((_id, _key)): Path<(String, String)>,
    axum::Json(body): axum::Json<Value>,
) -> StatusCode {
    let value = body["value"].as_str().unwrap_or_default().to_owned();
    let land = Signal::new();
    state
        .lock()
        .unwrap()
        .puts
        .push((value.clone(), land.clone()));
    // The server applies the write when it lands, whether or not the client still waits.
    let applied = tokio::spawn({
        let state = state.clone();
        async move {
            land.cancelled().await;
            let mut server = state.lock().unwrap();
            server.value = value;
            server.applied += 1;
        }
    });
    let _ = applied.await;
    StatusCode::NO_CONTENT
}

async fn serve() -> (String, Shared) {
    let state: Shared = Arc::default();
    let app = axum::Router::new()
        .route(
            "/api/experimental/session/{id}/instructions/entries/{key}",
            put(put_entry),
        )
        .with_state(state.clone());
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    (format!("http://{address}"), state)
}

/// Bounded poll (4 s) until `done` holds; the case under test never depends on the pause.
async fn until(what: &str, done: impl Fn() -> bool) {
    for _ in 0..400 {
        if done() {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll until a condition holds, never a read-back after a pause
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("{what} never happened");
}

async fn reached(state: &Shared, count: usize) {
    for _ in 0..400 {
        if state.lock().unwrap().puts.len() >= count {
            return;
        }
        // discipline-allow: test-fixed-sleep bounded poll for the mock server's received writes
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    panic!("write {count} never arrived");
}

fn land(state: &Shared, index: usize) {
    state.lock().unwrap().puts[index].1.abort();
}

#[tokio::test]
async fn an_aborted_earlier_write_is_overwritten_again_and_the_withdrawal_fails_closed() {
    let (url, state) = serve().await;
    let entry = Arc::new(GoatEntry::new(
        Api::new(Http::new(&url, None).unwrap()),
        "native-1".into(),
    ));
    let waits: Arc<Mutex<Vec<(Duration, Signal)>>> = Arc::default();
    let recorded = waits.clone();
    let wait: Delay = Arc::new(move |duration, signal: Signal| {
        let gate = Signal::new();
        recorded.lock().unwrap().push((duration, gate.clone()));
        Box::pin(async move {
            tokio::select! {
                _ = gate.cancelled() => Ok(()),
                _ = signal.cancelled() => Err(Cancelled),
            }
        })
    });
    let turn_start = Signal::new();
    let write = tokio::spawn({
        let entry = entry.clone();
        let signal = turn_start.clone();
        async move {
            entry
                .write("GOAT rules\n<goat_memory>x</goat_memory>", &signal)
                .await
        }
    });
    reached(&state, 1).await;
    turn_start.abort();
    assert!(write.await.unwrap().is_err());
    let withdrawn = tokio::spawn({
        let entry = entry.clone();
        let wait = wait.clone();
        async move { entry.replace("GOAT rules", &wait, &Signal::new()).await }
    });
    reached(&state, 2).await;
    land(&state, 1);
    until("the withdrawal write applied", || {
        state.lock().unwrap().applied >= 1
    })
    .await;
    // The aborted turn-start write reaches the server only now.
    land(&state, 0);
    until("the late write applied", || {
        state.lock().unwrap().applied >= 2
    })
    .await;
    until("the withdrawal waits to settle", || {
        waits
            .lock()
            .unwrap()
            .iter()
            .any(|(d, _)| *d == GOAT_ENTRY_SETTLE)
    })
    .await;
    let settle = waits
        .lock()
        .unwrap()
        .iter()
        .find(|(d, _)| *d == GOAT_ENTRY_SETTLE)
        .map(|(_, gate)| gate.clone());
    settle
        .expect("the withdrawal settles and writes again")
        .abort();
    reached(&state, 3).await;
    land(&state, 2);
    // Rewritten clean, yet the withdrawal fails closed: the abandoned write could still land later
    // (nothing cancels it on the server), so the host stops the session.
    let error = withdrawn.await.unwrap().unwrap_err();
    assert_eq!(
        error,
        EngineError::Transport(
            "OpenCode 2 replaced GOAT's instructions, but an earlier write may still land".into()
        )
    );
    assert_eq!(state.lock().unwrap().value, "GOAT rules");
    assert!(
        waits
            .lock()
            .unwrap()
            .iter()
            .any(|(d, _)| *d == GOAT_ENTRY_WITHDRAW),
        "still bounded at 10 s"
    );
}

#[tokio::test]
async fn a_withdrawal_without_an_abandoned_write_writes_once() {
    let (url, state) = serve().await;
    let entry = GoatEntry::new(Api::new(Http::new(&url, None).unwrap()), "native-1".into());
    let waiter = tokio::spawn({
        let state = state.clone();
        async move {
            reached(&state, 1).await;
            land(&state, 0);
        }
    });
    entry
        .replace("", &crate::v2::timing::delay(), &Signal::new())
        .await
        .unwrap();
    waiter.await.unwrap();
    assert_eq!(state.lock().unwrap().puts.len(), 1);
}
