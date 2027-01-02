use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt as _, AsyncWriteExt as _, BufReader, DuplexStream};

use super::super::super::android_bridge_client::line_frames;
use super::super::super::android_bridge_protocol::{BridgeRequest, safe_code};
use super::*;

/// The files the companion app tests itself against.
fn app_fixture(name: &str) -> Value {
    let root = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../apps/android-bridge/fixtures/goat2-android-bridge-v1/"
    );
    serde_json::from_str(&std::fs::read_to_string(format!("{root}{name}")).unwrap()).unwrap()
}

/// Answers every request with what `phone` says: a result, or an error code.
fn session(
    mut phone: impl FnMut(&str, &Value) -> Result<Value, &'static str> + Send + 'static,
) -> AndroidBridgeSession {
    let (host, far) = tokio::io::duplex(1024 * 1024);
    let (sink, stream) = line_frames(host);
    let session = AndroidBridgeSession::start(sink, stream, Default::default(), Default::default());
    session.set_live_epoch(Some(1));
    tokio::spawn(async move {
        let mut far: BufReader<DuplexStream> = BufReader::new(far);
        let mut line = String::new();
        while far.read_line(&mut line).await.is_ok_and(|n| n > 0) {
            let request: Value = serde_json::from_str(&line).unwrap();
            line.clear();
            let id = &request["id"];
            let answer = match phone(request["op"].as_str().unwrap(), &request["params"]) {
                Ok(result) => json!({ "id": id, "ok": true, "result": result }),
                Err(code) => json!({ "id": id, "ok": false, "error": { "code": code } }),
            };
            let frame = format!("{answer}\n");
            if far.get_mut().write_all(frame.as_bytes()).await.is_err() {
                return;
            }
        }
    });
    session
}

const ID: &str = "00000000000000000000000000000001";

fn encoded(bytes: &[u8]) -> String {
    base64::engine::general_purpose::STANDARD.encode(bytes)
}

/// A phone with one shared file. It hands out `served`, which may not be what it announced.
fn sharing(announced: &'static [u8], served: &'static [u8]) -> AndroidBridgeSession {
    let sha = sha256_hex(announced);
    session(move |op, params| match op {
        "file_list" => Ok(json!({ "files": [
            { "id": ID, "name": "a.txt", "size": announced.len(), "sha256": sha, "sharedAtMs": 5 },
            { "id": "../../x", "name": "bad", "size": 1, "sha256": sha, "sharedAtMs": 5 },
            { "id": ID, "name": "huge", "size": MAX_PHONE_FILE_BYTES + 1, "sha256": sha },
        ] })),
        "file_read" => {
            let from = params["offset"].as_u64().unwrap() as usize;
            let part = &served[from..served.len().min(from + 4)];
            Ok(json!({ "size": announced.len(), "sha256": sha, "dataBase64": encoded(part) }))
        }
        _ => Err("unknown_op"),
    })
}

#[tokio::test]
async fn a_shared_file_arrives_in_parts_and_only_as_it_was_announced() {
    let good = sharing(b"hello phone", b"hello phone");
    let listed = good.files().await.unwrap();
    assert_eq!(
        listed.len(),
        1,
        "rows that name a path or are too large are dropped"
    );
    assert_eq!(good.read_file(ID).await.unwrap().1, b"hello phone");
    let missing = good.read_file("00000000000000000000000000000002").await;
    assert_eq!(missing.unwrap_err().code, "file_not_found");
    let swapped = sharing(b"hello phone", b"other bytes").read_file(ID).await;
    assert_eq!(swapped.unwrap_err().code, "file_rejected");
    let endless = sharing(b"hello", b"hello and more").read_file(ID).await;
    assert_eq!(endless.unwrap_err().code, "invalid_response");
}

#[tokio::test]
async fn a_file_for_the_phone_goes_in_parts_that_fit_a_request() {
    let bytes: Vec<u8> = (0..PUT_BYTES * 2 + 7).map(|n| n as u8).collect();
    let expected = sha256_hex(&bytes);
    let mut got: Vec<u8> = Vec::new();
    let total = bytes.len();
    let phone = session(move |op, params| {
        assert_eq!(op, "file_put");
        assert_eq!(params["offset"], got.len());
        assert_eq!(params.get("sha256").is_some(), got.is_empty());
        let part = params["dataBase64"].as_str().unwrap();
        got.extend(
            base64::engine::general_purpose::STANDARD
                .decode(part)
                .unwrap(),
        );
        if got.len() < total {
            return Ok(json!({ "received": got.len() }));
        }
        assert_eq!(sha256_hex(&got), expected);
        Ok(json!({ "received": got.len(), "savedAs": "n (1).bin" }))
    });
    assert_eq!(
        phone.put_file("n.bin", &bytes, 1).await.unwrap(),
        "n (1).bin"
    );
    let empty = session(|_, _| Ok(json!({ "received": 0, "savedAs": "empty" })));
    assert_eq!(empty.put_file("empty", b"", 1).await.unwrap(), "empty");
}

#[tokio::test]
async fn a_transfer_ends_with_the_lease_and_says_what_is_known() {
    let phone = session(|_, _| Ok(json!({ "received": 1, "savedAs": "x" })));
    phone.set_live_epoch(Some(2));
    let lost = phone.put_file("x", b"x", 1).await.unwrap_err();
    assert!(!lost.maybe_sent);
    assert!(phone.remove_file(ID, 1).await.is_err());
    let failing = session(|_, _| Err("file_save_failed"));
    assert!(failing.put_file("x", b"x", 1).await.unwrap_err().maybe_sent);
    let mut parts = 0;
    let early = session(move |_, _| {
        parts += 1;
        if parts == 1 {
            Ok(json!({ "received": PUT_BYTES }))
        } else {
            Err("internal")
        }
    });
    let bytes = vec![0; PUT_BYTES * 3];
    let err = early.put_file("x", &bytes, 1).await.unwrap_err();
    assert!(!err.maybe_sent, "the file never got complete");
    let old = session(|_, _| Err("unknown_op"));
    assert_eq!(old.files().await.unwrap_err().code, "unknown_op");
}

#[test]
fn the_fixtures_of_the_companion_app_fit_this_host() {
    for case in app_fixture("operations.json")["cases"].as_array().unwrap() {
        // The app also takes a tap by element. This host always sends the point it checked.
        if case["name"] == "tap an element" {
            continue;
        }
        let request: BridgeRequest = serde_json::from_value(case["request"].clone())
            .unwrap_or_else(|e| panic!("{}: {e}", case["name"]));
        let changes = [
            "tap",
            "swipe",
            "pinch",
            "rotate",
            "type",
            "press",
            "open_app",
            "notification_reply",
            "file_remove",
            "file_put",
        ];
        let op = case["request"]["op"].as_str().unwrap();
        assert_eq!(request.command.is_control(), changes.contains(&op), "{op}");
    }
    for code in app_fixture("errors.json")["codes"]
        .as_object()
        .unwrap()
        .keys()
    {
        assert_eq!(
            safe_code(code).0,
            code,
            "the host does not know this refusal"
        );
    }
    let limits = &app_fixture("operations.json")["limits"];
    assert_eq!(limits["maxFileBytes"], MAX_PHONE_FILE_BYTES);
    assert_eq!(limits["maxFilePutBytes"], PUT_BYTES);
}
