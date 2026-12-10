//! Unit tests for the MSP wire over in-memory pipes.

use std::sync::Arc;
use std::time::Duration;

use goat2_engine_api::{SendGate, SendPermit, SendRefused};
use serde_json::{Map, Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader, DuplexStream, Lines};
use tokio::sync::mpsc;

use super::*;

struct Peer {
    lines: Lines<BufReader<DuplexStream>>,
    out: DuplexStream,
}

impl Peer {
    async fn next(&mut self) -> Value {
        let line = tokio::time::timeout(Duration::from_secs(5), self.lines.next_line())
            .await
            .expect("frame in time")
            .expect("readable")
            .expect("a frame");
        serde_json::from_str(&line).expect("JSON frame")
    }

    async fn send(&mut self, raw: &str) {
        self.out.write_all(raw.as_bytes()).await.expect("write");
        self.out.write_all(b"\n").await.expect("write");
    }

    async fn answer(&mut self, request: &Value, result: Value) {
        let frame = json!({ "jsonrpc": "2.0", "id": request["id"], "result": result });
        self.send(&frame.to_string()).await;
    }
}

fn connect() -> (MspClient, mpsc::UnboundedReceiver<MspInbound>, Peer) {
    connect_with(ServerRequests::Receipt)
}

fn connect_with(
    requests: ServerRequests,
) -> (MspClient, mpsc::UnboundedReceiver<MspInbound>, Peer) {
    let (client_in, server_in) = tokio::io::duplex(1 << 16);
    let (server_out, client_out) = tokio::io::duplex(1 << 16);
    let (client, inbound) = MspClient::start_io(client_in, client_out, requests);
    let peer = Peer {
        lines: BufReader::new(server_in).lines(),
        out: server_out,
    };
    (client, inbound, peer)
}

async fn inbound(rx: &mut mpsc::UnboundedReceiver<MspInbound>) -> MspInbound {
    tokio::time::timeout(Duration::from_secs(5), rx.recv())
        .await
        .expect("inbound in time")
        .expect("inbound open")
}

fn params(value: Value) -> Map<String, Value> {
    match value {
        Value::Object(map) => map,
        _ => Map::new(),
    }
}

#[tokio::test]
async fn request_omits_absent_params_and_reads_the_result() {
    let (client, _rx, mut peer) = connect();
    let call = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .request("model/list", None, Duration::from_secs(5))
                .await
        }
    });
    let frame = peer.next().await;
    assert_eq!(frame["jsonrpc"], "2.0");
    assert_eq!(frame["method"], "model/list");
    assert!(frame.get("params").is_none());
    assert!(frame["id"].is_string());
    peer.answer(&frame, json!({ "models": [] })).await;
    assert_eq!(call.await.unwrap(), Ok(json!({ "models": [] })));
}

#[tokio::test]
async fn errors_carry_their_kind_and_malformed_answers_are_protocol_errors() {
    let (client, _rx, mut peer) = connect();
    for (reply, expected) in [
        (
            json!({ "error": { "code": -32030, "message": "no", "data": { "kind": "commandRejected" } } }),
            MspError::Remote {
                kind: "commandRejected".into(),
                message: "no".into(),
            },
        ),
        (
            json!({ "error": { "code": -32030, "message": "no" } }),
            MspError::Protocol("MSP error response has no data.kind".into()),
        ),
        (
            json!({ "error": { "message": "no", "data": { "kind": "x" } } }),
            MspError::Protocol("error response has an invalid error object".into()),
        ),
        (
            json!({ "result": 3 }),
            MspError::Protocol("response result must be an object".into()),
        ),
        (
            json!({ "result": {}, "error": { "code": 1, "message": "m", "data": { "kind": "k" } } }),
            MspError::Protocol("response must carry exactly one of result or error".into()),
        ),
    ] {
        let call = tokio::spawn({
            let client = client.clone();
            async move {
                client
                    .request("x/y", Some(json!({})), Duration::from_secs(5))
                    .await
            }
        });
        let frame = peer.next().await;
        let mut answer = reply.as_object().cloned().unwrap_or_default();
        answer.insert("jsonrpc".into(), json!("2.0"));
        answer.insert("id".into(), frame["id"].clone());
        peer.send(&Value::Object(answer).to_string()).await;
        assert_eq!(call.await.unwrap(), Err(expected));
    }
}

#[tokio::test]
async fn a_response_with_both_result_and_error_also_fails_the_connection() {
    let (client, mut rx, mut peer) = connect();
    let call = tokio::spawn({
        let client = client.clone();
        async move { client.request("x/y", None, Duration::from_secs(5)).await }
    });
    let frame = peer.next().await;
    peer.send(&json!({ "jsonrpc": "2.0", "id": frame["id"], "result": {}, "error": { "code": 1, "message": "m", "data": { "kind": "k" } } }).to_string()).await;
    assert!(matches!(call.await.unwrap(), Err(MspError::Protocol(_))));
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ProtocolError(
            "inbound frame dropped: response must carry exactly one of result or error".into()
        )
    );
}

#[tokio::test]
async fn an_integer_id_never_answers_a_string_id_request() {
    let (client, mut rx, mut peer) = connect();
    let call = tokio::spawn({
        let client = client.clone();
        async move {
            client
                .request("x/y", None, Duration::from_millis(300))
                .await
        }
    });
    let frame = peer.next().await;
    let id: String = frame["id"]
        .as_str()
        .unwrap()
        .trim_start_matches('g')
        .to_string();
    let number: u64 = id.parse().unwrap();
    peer.send(&json!({ "jsonrpc": "2.0", "id": number, "result": {} }).to_string())
        .await;
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ProtocolError("response for unknown request id".into())
    );
    assert_eq!(call.await.unwrap(), Err(MspError::Timeout));
}

#[tokio::test]
async fn command_adds_a_v7_command_id_and_retries_only_overload() {
    let (client, _rx, mut peer) = connect();
    let call = tokio::spawn({
        let client = client.clone();
        async move {
            let mut options = CommandOptions::once(Duration::from_secs(10));
            options.max_attempts = 3;
            client
                .command("turn/start", params(json!({ "sessionId": "s" })), options)
                .await
        }
    });
    let first = peer.next().await;
    let command_id = first["params"]["commandId"].as_str().unwrap().to_string();
    assert_eq!(
        uuid::Uuid::parse_str(&command_id)
            .unwrap()
            .get_version_num(),
        7
    );
    peer.send(&json!({ "jsonrpc": "2.0", "id": first["id"], "error": { "code": -32001, "message": "busy", "data": { "kind": "overloaded" } } }).to_string()).await;
    let second = peer.next().await;
    assert_ne!(second["id"], first["id"]);
    assert_eq!(second["params"], first["params"]);
    peer.answer(
        &second,
        json!({ "commandId": command_id, "turnId": command_id }),
    )
    .await;
    assert_eq!(call.await.unwrap().unwrap()["turnId"], json!(command_id));

    let call = tokio::spawn({
        let client = client.clone();
        async move {
            let mut options = CommandOptions::once(Duration::from_secs(10));
            options.max_attempts = 3;
            client.command("turn/start", Map::new(), options).await
        }
    });
    let frame = peer.next().await;
    peer.send(&json!({ "jsonrpc": "2.0", "id": frame["id"], "error": { "code": -32030, "message": "no", "data": { "kind": "commandRejected" } } }).to_string()).await;
    let error = call.await.unwrap().unwrap_err();
    assert!(error.is_admission_refusal());
}

#[tokio::test]
async fn an_ack_that_echoes_another_command_id_is_refused() {
    let (client, _rx, mut peer) = connect();
    let call = tokio::spawn({
        let client = client.clone();
        async move {
            let mut options = CommandOptions::once(Duration::from_secs(5));
            options.command_id = Some("018f6a24-9999-7bbb-8ccc-00000000feed".into());
            client.command("approval/decide", Map::new(), options).await
        }
    });
    let frame = peer.next().await;
    assert_eq!(
        frame["params"]["commandId"],
        "018f6a24-9999-7bbb-8ccc-00000000feed"
    );
    peer.answer(&frame, json!({ "commandId": "other" })).await;
    assert!(matches!(call.await.unwrap(), Err(MspError::Protocol(_))));
}

struct Refusing;

#[async_trait::async_trait]
impl SendGate for Refusing {
    async fn acquire(&self) -> Result<SendPermit, SendRefused> {
        Err(SendRefused)
    }
}

#[tokio::test]
async fn a_refused_gate_writes_nothing() {
    let (client, _rx, mut peer) = connect();
    let mut options = CommandOptions::once(Duration::from_secs(5));
    options.gate = Some(Arc::new(Refusing));
    let error = client
        .command("turn/start", Map::new(), options)
        .await
        .unwrap_err();
    assert_eq!(error, MspError::SendRefused);
    client.notify("initialized").await.unwrap();
    assert_eq!(
        peer.next().await,
        json!({ "jsonrpc": "2.0", "method": "initialized" })
    );
}

#[tokio::test]
async fn server_requests_get_receipts_or_method_not_found() {
    let (_client, mut rx, mut peer) = connect();
    peer.send(
        r#"{"jsonrpc":"2.0","id":7,"method":"approval/request","params":{"approvalId":"a"}}"#,
    )
    .await;
    assert_eq!(
        peer.next().await,
        json!({ "jsonrpc": "2.0", "id": 7, "result": {} })
    );
    peer.send(r#"{"jsonrpc":"2.0","id":8,"method":"userInput/request","params":{}}"#)
        .await;
    assert_eq!(
        peer.next().await,
        json!({ "jsonrpc": "2.0", "id": 8, "result": {} })
    );
    peer.send(r#"{"jsonrpc":"2.0","id":9,"method":"fs/read","params":{}}"#)
        .await;
    let reply = peer.next().await;
    assert_eq!(reply["id"], 9);
    assert_eq!(reply["error"]["code"], -32601);
    assert_eq!(reply["error"]["data"]["kind"], "methodNotFound");
    for method in ["approval/request", "userInput/request", "fs/read"] {
        assert_eq!(
            inbound(&mut rx).await,
            MspInbound::ServerRequest {
                method: method.into()
            }
        );
    }
    peer.send(r#"{"jsonrpc":"2.0","id":"s1","method":"approval/request"}"#)
        .await;
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ProtocolError("server request id must be a positive integer".into())
    );
}

#[tokio::test]
async fn text_generation_refuses_and_the_probe_does_not_know_server_requests() {
    let (_client, mut rx, mut peer) = connect_with(ServerRequests::Refuse);
    peer.send(r#"{"jsonrpc":"2.0","id":3,"method":"approval/request","params":{}}"#)
        .await;
    let reply = peer.next().await;
    assert_eq!(reply["error"]["code"], -32603);
    assert_eq!(reply["error"]["data"]["kind"], "internal");
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ServerRequest {
            method: "approval/request".into()
        }
    );
    let (_client, _rx, mut peer) = connect_with(ServerRequests::MethodNotFound);
    peer.send(r#"{"jsonrpc":"2.0","id":4,"method":"approval/request","params":{}}"#)
        .await;
    assert_eq!(peer.next().await["error"]["data"]["kind"], "methodNotFound");
}

#[tokio::test]
async fn notifications_flow_in_order_and_bad_frames_are_protocol_errors() {
    let (_client, mut rx, mut peer) = connect();
    peer.send(r#"{"jsonrpc":"2.0","method":"item/delta","params":{"delta":"a"},"emittedAtMs":1}"#)
        .await;
    peer.out.write_all(b"\r\n\n").await.unwrap();
    peer.send(r#"{"jsonrpc":"2.0","method":"initialized-ish"}"#)
        .await;
    peer.send("not json").await;
    peer.send(r#"{"method":"no/version"}"#).await;
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::Notification {
            method: "item/delta".into(),
            params: json!({ "delta": "a" })
        }
    );
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::Notification {
            method: "initialized-ish".into(),
            params: json!({})
        }
    );
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ProtocolError("inbound frame dropped: record is not JSON".into())
    );
    assert_eq!(
        inbound(&mut rx).await,
        MspInbound::ProtocolError("inbound frame is not a JSON-RPC 2.0 object".into())
    );
    drop(peer);
    assert!(matches!(inbound(&mut rx).await, MspInbound::Closed(_)));
}

#[test]
fn auth_heuristic_matches_the_helper_regex() {
    for text in [
        "Not authenticated",
        "please LOGIN",
        "sign in required",
        "sign-in",
        "signin",
        "Unauthorized",
    ] {
        assert!(looks_like_auth(text), "{text}");
    }
    for text in ["model overloaded", "signal interrupted", "sig in"] {
        assert!(!looks_like_auth(text), "{text}");
    }
}

#[test]
fn retry_delay_stays_under_the_sdk_ceiling() {
    for attempt in 1..40 {
        let ceiling = 2_000u64.min(50u64 << (attempt - 1).min(16));
        assert!(retry_delay(attempt) <= Duration::from_millis(ceiling));
    }
}
