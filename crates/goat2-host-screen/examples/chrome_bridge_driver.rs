//! Runs the production Chrome bridge for `apps/chrome-extension/e2e`: Chrome starts this binary as its native
//! messaging host, and the harness drives the broker and the Chrome engine with one JSON object per line.

use goat2_contracts::screen_relay::{ScreenRelayThreadKey, ScreenTabRequest};
use goat2_host_screen::chrome_bridge::broker::{
    ChromeBridgeBroker, ChromeBridgeError, ChromeBridgeEvent,
};
use goat2_host_screen::chrome_bridge::shim;
use goat2_host_screen::screen::engines::{ChromeExtensionEngine, ExternalTabEngine};
use goat2_host_screen::screen::relay::TabSend;
use serde_json::{Value, json};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncBufReadExt, BufReader};
use tokio::time::Instant;

fn say(line: &Value) {
    println!("{line}");
}

fn event_frame(event: ChromeBridgeEvent) -> Value {
    use ChromeBridgeEvent as E;
    match event {
        E::ProfileConnected(info) => json!({"t": "connected", "profile": info}),
        E::ProfileDisconnected { reason, .. } => json!({"t": "disconnected", "reason": reason}),
        E::CdpEvent {
            tab_id,
            session_id,
            method,
            params,
            ..
        } => {
            json!({"t": "cdp.event", "tabId": tab_id, "sessionId": session_id, "method": method, "params": params})
        }
        E::CdpDetach { tab_id, reason, .. } => {
            json!({"t": "cdp.detach", "tabId": tab_id, "reason": reason})
        }
        E::HumanYield { tab_id, reason, .. } => {
            json!({"t": "human.yield", "tabId": tab_id, "reason": reason})
        }
        E::HumanResume { tab_id, .. } => json!({"t": "human.resume", "tabId": tab_id}),
        E::DownloadEvent {
            tab_id,
            download_id,
            filename,
            state,
            ..
        } => {
            json!({"t": "download.event", "tabId": tab_id, "downloadId": download_id, "filename": filename, "state": state})
        }
        E::TabUpdated {
            tab_id,
            url,
            status,
            ..
        } => {
            json!({"t": "tab.updated", "tabId": tab_id, "url": url, "status": status})
        }
        E::TabRemoved { tab_id, .. } => json!({"t": "tab.removed", "tabId": tab_id}),
        E::ActiveTabChanged {
            tab_id,
            window_id,
            url,
            status,
            sensitive,
            incognito,
            ..
        } => {
            json!({"t": "active_tab.changed", "tabId": tab_id, "windowId": window_id, "url": url, "status": status, "sensitive": sensitive, "incognito": incognito})
        }
    }
}

fn bridge_answer(answer: Result<Value, ChromeBridgeError>) -> Value {
    match answer {
        Ok(value) => json!({"ok": true, "value": value}),
        Err(ChromeBridgeError::Remote {
            code,
            cdp_code,
            message,
            nothing_sent,
            next_step,
        }) => {
            json!({"ok": false, "error": {"code": code, "cdpCode": cdp_code, "message": message, "nothingSent": nothing_sent, "nextStep": next_step}})
        }
        Err(other) => {
            json!({"ok": false, "error": {"code": other.wire_code(), "message": other.to_string(), "nothingSent": false}})
        }
    }
}

async fn answer(broker: &ChromeBridgeBroker, engine: &ChromeExtensionEngine, ask: &Value) -> Value {
    let text = |key: &str| ask[key].as_str().unwrap_or_default();
    let deadline =
        Instant::now() + Duration::from_millis(ask["budgetMs"].as_u64().unwrap_or(15_000));
    let handle = broker.handle();
    let profile = match handle.resolve_profile(None) {
        Ok(info) => info.profile_key,
        Err(error) => return bridge_answer(Err(error)),
    };
    match text("kind") {
        "lifecycle" => bridge_answer(
            handle
                .send_lifecycle_req(&profile, text("op"), ask["payload"].clone(), deadline)
                .await,
        ),
        "cdp" => bridge_answer(
            handle
                .send_cdp_call(
                    &profile,
                    ask["tabId"].as_i64().unwrap_or_default(),
                    ask["sessionId"].as_str(),
                    text("method"),
                    ask["params"].clone(),
                    deadline,
                )
                .await,
        ),
        kind => {
            let Some(thread) = ScreenRelayThreadKey::new(text("threadKey")) else {
                return json!({"ok": false, "error": {"code": "bad_thread_key"}});
            };
            if kind == "turn_ended" {
                engine.notify_turn_ended(&thread).await;
                return json!({"ok": true});
            }
            let request: ScreenTabRequest = match serde_json::from_value(ask["request"].clone()) {
                Ok(request) => request,
                Err(error) => {
                    return json!({"ok": false, "error": {"code": "bad_request", "message": error.to_string()}});
                }
            };
            match engine.send(&thread, request, deadline).await {
                TabSend::Answered(outcome) => json!({"ok": true, "value": outcome}),
                other => json!({"ok": false, "error": {"code": format!("{other:?}")}}),
            }
        }
    }
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    // The shim starts its own runtime, so it runs before this one exists.
    if let Some(code) = shim::maybe_run_from_args() {
        std::process::exit(code);
    }
    drive()
}

#[tokio::main]
async fn drive() -> Result<(), Box<dyn std::error::Error>> {
    let data_dir = PathBuf::from(
        std::env::args()
            .nth(1)
            .ok_or("usage: chrome_bridge_driver <data-dir>")?,
    );
    let broker = Arc::new(ChromeBridgeBroker::start(&data_dir, "0.1.0-e2e")?);
    let engine = Arc::new(ChromeExtensionEngine::new(
        "e2e",
        Some(broker.handle()),
        Some(data_dir),
    ));
    let mut events = broker.handle().subscribe_events();
    tokio::spawn(async move {
        while let Ok(event) = events.recv().await {
            say(&event_frame(event));
        }
    });
    let mut lines = BufReader::new(tokio::io::stdin()).lines();
    while let Some(line) = lines.next_line().await? {
        let ask: Value = serde_json::from_str(&line)?;
        let (broker, engine) = (broker.clone(), engine.clone());
        tokio::spawn(async move {
            let mut reply = answer(&broker, &engine, &ask).await;
            reply["t"] = json!("reply");
            reply["id"] = ask["id"].clone();
            say(&reply);
        });
    }
    Ok(())
}
