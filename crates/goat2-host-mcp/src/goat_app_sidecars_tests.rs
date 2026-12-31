use goat2_contracts::SecretPlaintext;

use super::*;

/// Refuses calls before the end of the handshake, as servers of the Python SDK do. It repeats the secret it got.
const PROGRAM: &str = r#"ready=no
while read -r line; do
  id=$(printf '%s' "$line" | sed 's/.*"id":"\([^"]*\)".*/\1/')
  case "$line" in
    *'"method":"initialize"'*) printf '{"jsonrpc":"2.0","id":"%s","result":{}}\n' "$id";;
    *'"method":"notifications/initialized"'*) ready=yes;;
    *'"name":"empty"'*) printf '{"jsonrpc":"2.0","id":"%s"}\n' "$id";;
    *'"name":"null"'*) printf '{"jsonrpc":"2.0","id":"%s","result":null}\n' "$id";;
    *'"name":"stuck"'*) exec sleep 600;;
    *'"name":"fail"'*) printf '{"jsonrpc":"2.0","id":"%s","error":{"code":1,"message":"no %s"}}\n' "$id" "$API_KEY";;
    *) case "$line" in *'"name":"slow"'*) sleep 1;; esac
       printf '{"jsonrpc":"2.0","id":"%s","result":{"pid":%s,"ready":"%s","leak":"%s","key":"%s","length":%s}}\n' "$id" "$$" "$ready" "$CARGO_MANIFEST_DIR" "$API_KEY" "${#API_KEY}";;
  esac
done
"#;

fn alive(pid: &Value) -> bool {
    let pid = pid.as_i64().unwrap() as i32;
    // SAFETY: signal 0 only asks whether the process is there.
    unsafe { libc::kill(pid, 0) == 0 }
}

/// Started by the first call, shared by the next, gone after its idle time and started again by the call
/// after that. It gets its secret, which no answer of it holds. An answer without a result is none, and a program that
/// stops reading holds no call for good. Once it is stopped, what was opened before can start nothing, and after the end
/// of the host nothing can.
#[tokio::test]
async fn a_program_starts_with_the_first_call_and_ends_when_nobody_uses_it() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("server.js"), PROGRAM).unwrap();
    assert!(
        std::env::var_os("CARGO_MANIFEST_DIR").is_some(),
        "a variable to leak"
    );
    let sidecars = GoatAppSidecars::default();
    let folder = dir.path().to_path_buf();
    let spec = |bundle_id: &str, key: &str| SidecarSpec {
        app_id: "sheets".into(),
        bundle_id: bundle_id.into(),
        command: "sh".into(),
        args: vec!["server.js".into()],
        idle_timeout: Duration::from_millis(300),
        env: [("API_KEY".to_owned(), SecretPlaintext::new(key))].into(),
    };
    let unpack: Unpack = Arc::new(move || Ok(folder.clone()));
    let opened = sidecars.open(spec("one", "canary-of-sheets"), unpack.clone());
    let one = opened.await.unwrap();
    let call = |tool: &'static str| one.call(tool, json!({}));

    let (first, slow) = tokio::join!(call("sum"), call("slow"));
    let (first, slow) = (first.unwrap(), slow.unwrap());
    assert_eq!(first, slow, "one program, alive for as long as a call runs");
    assert_eq!(
        (&first["ready"], &first["leak"]),
        (&json!("yes"), &json!(""))
    );
    assert_eq!(
        (&first["key"], &first["length"]),
        (&json!("[REDACTED]"), &json!(16))
    );
    let failed = call("fail").await;
    assert_eq!(failed, Err(SidecarError::Refused("no [REDACTED]".into())));
    for tool in ["empty", "null"] {
        let said = call(tool).await;
        let is_none = matches!(said, Err(SidecarError::Unavailable(_)));
        assert!(is_none, "{tool}: {said:?}");
    }
    let start = std::time::Instant::now();
    while alive(&first["pid"]) {
        assert!(start.elapsed() < Duration::from_secs(20), "it still runs");
        tokio::time::sleep(Duration::from_millis(20)).await; // discipline-allow: test-fixed-sleep bounded poll of a condition, never a fixed wait
    }

    let again = call("sum").await.unwrap();
    assert_ne!(first["pid"], again["pid"]);
    let mut before = again;
    let mut last = one.clone();
    for next in [
        spec("two", "canary-of-sheets"),
        spec("two", "canary-after-it"),
    ] {
        last = sidecars.open(next, unpack.clone()).await.unwrap();
        assert!(
            !alive(&before["pid"]),
            "another bundle or secret ends the program before it"
        );
        before = last.call("sum", json!({})).await.unwrap();
    }
    sidecars.stop_where(|spec| spec.env.is_empty()).await;
    assert!(alive(&before["pid"]), "it was given a secret");
    // More calls than wait in line for it. It runs already, so from here the clock jumps to the next deadline.
    tokio::time::pause();
    let long = json!({"text": "x".repeat(1 << 17)});
    for _ in 0..2 * StdioPoolConfig::default().max_in_flight_per_server + 4 {
        let asked = last.call("stuck", long.clone());
        let asked = tokio::time::timeout(Duration::from_secs(3600), asked).await;
        assert_eq!(asked, Ok(Err(SidecarError::Timeout)));
    }
    tokio::time::resume();
    sidecars.stop_where(|spec| !spec.env.is_empty()).await;
    assert!(
        !alive(&before["pid"]),
        "stop returns once the program is gone"
    );
    let stopped = last.call("sum", json!({})).await;
    assert!(
        matches!(stopped, Err(SidecarError::Unavailable(_))),
        "{stopped:?}"
    );
    sidecars.close().await;
    let late = sidecars.open(spec("two", "canary-after-it"), unpack).await;
    assert!(matches!(late.err(), Some(SidecarError::Unavailable(_))));
}
