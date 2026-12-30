use std::sync::Arc;
use std::time::Duration;

use futures_util::{SinkExt, StreamExt};
use goat2_host::engine::fake::{FakeEngine, FakeScript};
use serde_json::Value;
use tokio_tungstenite::tungstenite::{Message, Utf8Bytes};

#[path = "fake_config.rs"]
mod fake_config;
pub use fake_config::fake_config;

pub type Ws =
    tokio_tungstenite::WebSocketStream<tokio_tungstenite::MaybeTlsStream<tokio::net::TcpStream>>;

pub async fn next_text(ws: &mut Ws) -> Utf8Bytes {
    loop {
        let msg = tokio::time::timeout(Duration::from_secs(30), ws.next())
            .await
            .expect("frame in time")
            .expect("open")
            .expect("ok");
        if let Message::Text(text) = msg {
            return text;
        }
    }
}

pub async fn next_frame(ws: &mut Ws) -> Value {
    serde_json::from_str(&next_text(ws).await).unwrap()
}

pub async fn until(ws: &mut Ws, pred: impl Fn(&Value) -> bool) -> Value {
    loop {
        let frame = next_frame(ws).await;
        if pred(&frame) {
            return frame;
        }
    }
}

pub async fn send(ws: &mut Ws, frame: impl std::borrow::Borrow<Value>) {
    ws.send(Message::text(frame.borrow().to_string()))
        .await
        .unwrap();
}

pub async fn start(dir: &std::path::Path) -> goat2_host::server::Running {
    goat2_host::server::start_with_engine(
        fake_config(dir),
        Some(Arc::new(FakeEngine::new(FakeScript::default()))),
    )
    .await
    .unwrap()
}

pub async fn connect(server: &goat2_host::server::Running) -> Ws {
    tokio_tungstenite::connect_async(format!("{}?token=ui-secret", server.ready.ws_url))
        .await
        .unwrap()
        .0
}
