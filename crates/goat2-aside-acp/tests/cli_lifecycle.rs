//! The whole life of a session over a fake Aside CLI.
#![cfg(unix)]

mod support;

use goat2_aside_acp::config::AsideAcpConfig;
use goat2_aside_acp::state::{ActiveSessionJournalEntry, StateStore};
use serde_json::{Value, json};
use support::{TestClient, cli_config, write_cli};

fn say(session: &str, text: &str) -> Value {
    json!({ "sessionId": session, "prompt": [{ "type": "text", "text": text }] })
}

#[tokio::test]
async fn fake_cli_full_lifecycle_streaming_handoff_cancel_delete_and_orphan_sweep() {
    let dir = tempfile::tempdir().expect("tempdir");
    let log_path = dir.path().join("cli.log");
    let started_flag = dir.path().join("hang-started");
    let context = dir.path().join("context");
    std::fs::write(&context, r#"{"usedTokens":0,"totalTokens":0}"#).expect("context");
    let fake_cli = write_cli(
        dir.path(),
        &format!(
            r#"#!/bin/sh
case "$1" in repl) cat "{context}.tools" && touch "{context}.looked"; exit ;; esac
echo "ARGV: $*" >> "{log}"
case "$1" in
  usage)
    echo '{{"plan":{{"slug":"free","name":"Free"}},"weekly":{{"remainingPercent":92}}}}'
    exit 0
    ;;
  exec)
    echo "created new session: ses_cli_001" >&2
    case "$*" in
      *HANG_PLEASE*)
        echo "started" > "{started}"
        trap 'exit 143' TERM
        while :; do :; done
        ;;
      *)
        echo "Thinking: checking workspace" >&2
        printf '\n%s\n' "browser_open(url: 'https://example.com') [tc_9]" >&2
        echo " > page loaded" >&2
        printf "Hello from fake aside!"
        exit 0
        ;;
    esac
    ;;
  session)
    sub="$2"
    case "$sub" in
      resume)
        case "$*" in *GONE*) until [ -e "{context}.looked" ]; do sleep 0.02; done; sleep 0.3 ;; esac
        case "$*" in *GONE) printf '\nError: Session not found\n' >&2; exit 1 ;; esac
        echo "continuing existing session: $5" >&2
        case "$*" in *WORKED*) printf 'Some text. '; sleep 0.2; printf '\nError: Session not found\n' >&2; exit 1 ;; esac
        case "$*" in *GONE*) printf '\nError: Session not found\n' >&2; exit 1 ;; esac
        printf "Resumed reply!"
        exit 0
        ;;
      inspect) echo "{{\"session\":{{\"contextWindow\":$(cat "{context}")}}}}" ;;
      stop|delete)
        echo '{{"outcome":"ok"}}'
        exit 0
        ;;
    esac
    ;;
esac
exit 0
"#,
            context = context.display(),
            log = log_path.display(),
            started = started_flag.display()
        ),
    );

    let state_dir = dir.path().join("state");
    let models_path = dir.path().join("models.toml");
    std::fs::write(
        &models_path,
        r#"
[[sources]]
id = "opencodex"
label = "Opencodex"

[[models]]
id = "opencodex/gpt-6.1-terra"
name = "gpt-6.1-terra (native)"
short_name = "gpt-6.1-terra"
provider = "opencodex"
source_label = "Opencodex"
context_window_tokens = 400000
efforts = ["low", "medium", "high", "xhigh", "ultrabrowse"]
speeds = ["standard", "fast", "ultrafast"]
"#,
    )
    .expect("write models.toml");

    // Pre-seed a dead PID in the zombie recovery journal to verify startup sweep.
    let store = StateStore::new(state_dir.clone());
    store
        .record_active_session(ActiveSessionJournalEntry {
            acp_session_id: "acp_orphan".to_owned(),
            aside_session_id: "ses_orphan_999".to_owned(),
            transport: "cli_fallback".to_owned(),
            remote_host_id: None,
            pid: 999_999,
            profile_key: "u0".to_owned(),
            started_at_ms: 1,
        })
        .expect("seed orphan");

    let cfg = AsideAcpConfig {
        account: Some("u0".to_owned()),
        models_config_path: models_path,
        goat_mcp_url: Some("http://127.0.0.1:2/mcp".to_owned()),
        ..cli_config(dir.path(), fake_cli)
    };

    let mut client = TestClient::start(cfg);

    let (init_resp, _) = client
        .call("initialize", json!({ "protocolVersion": 1 }))
        .await;
    assert_eq!(init_resp["result"]["agentInfo"]["name"], "aside-acp");
    assert_eq!(
        init_resp["result"]["agentCapabilities"]["loadSession"],
        false
    );
    assert!(
        init_resp["result"]["agentCapabilities"]["sessionCapabilities"]
            .get("resume")
            .is_some()
    );

    let work_dir = dir.path().join("project-alpha");
    std::fs::create_dir_all(&work_dir).expect("mkdir");
    let (sid, model_opt) = client.open_session(&work_dir).await;
    let sources = &model_opt["_meta"]["providerSources"];
    assert_eq!(sources[0]["label"], "Opencodex");
    assert_eq!(sources[1]["label"], "Aside Free");
    assert_eq!(sources[1]["remainingPercent"], 92);

    // Update options before turn 1.
    for (id, value) in [("thought_level", "ultrabrowse"), ("serviceTier", "fast")] {
        let option = json!({ "sessionId": sid, "configId": id, "value": value });
        let (set, _) = client.call("session/set_config_option", option).await;
        assert!(set.get("error").is_none());
    }

    // Turn 1: exec with explicit permission, model, effort, speed, cwd context, streaming chunks.
    let (prompt_resp, updates) = client
        .call("session/prompt", say(&sid, "Check status"))
        .await;
    assert_eq!(prompt_resp["result"]["stopReason"], "end_turn");
    let of_kind = |updates: &[Value], kind: &str| -> Vec<Value> {
        let updates = updates.iter().map(|u| u["params"]["update"].clone());
        updates.filter(|u| u["sessionUpdate"] == kind).collect()
    };
    assert!(!of_kind(&updates, "agent_thought_chunk").is_empty());
    assert_eq!(of_kind(&updates, "tool_call")[0]["toolCallId"], "tc_9");
    let results = of_kind(&updates, "tool_call_update");
    assert_eq!(results[0]["status"], "completed");
    let said = &of_kind(&updates, "agent_message_chunk")[0]["content"]["text"];
    assert_eq!(said, "Hello from fake aside!");
    assert!(of_kind(&updates, "usage_update").is_empty(), "{updates:?}");
    assert!(store.load_active_journal().is_empty());

    // Turn 2 (same selection): resumes existing session, whose context has a size now.
    let sized = r#"{"usedTokens":205283,"totalTokens":1000000}"#;
    std::fs::write(&context, sized).expect("context");
    let (resume_resp, resume_updates) = client.call("session/prompt", say(&sid, "Follow up")).await;
    assert_eq!(resume_resp["result"]["stopReason"], "end_turn");
    let said = &of_kind(&resume_updates, "agent_message_chunk")[0]["content"]["text"];
    assert_eq!(said, "Resumed reply!");
    let gauge = json!({ "sessionUpdate": "usage_update", "used": 205_283, "size": 1_000_000 });
    assert_eq!(of_kind(&resume_updates, "usage_update"), [gauge]);
    std::fs::write(&context, "null").expect("context");

    // Turn 3 (mid-thread model switch): transparently starts fresh exec with handoff summary.
    let normal = json!({ "sessionId": sid, "configId": "model", "value": "aside/normal" });
    let (switch_resp, _) = client.call("session/set_config_option", normal).await;
    assert!(switch_resp.get("error").is_none());
    let (post_switch, switch_updates) = client
        .call("session/prompt", say(&sid, "Continue on Aside Normal"))
        .await;
    assert_eq!(post_switch["result"]["stopReason"], "end_turn");
    assert!(of_kind(&switch_updates, "usage_update").is_empty());

    // Not a deleted session when the turn has done something: the error is shown and the session stays.
    let (worked, _) = client.call("session/prompt", say(&sid, "WORKED")).await;
    let message = worked["error"]["message"].as_str().expect("error");
    assert!(message.contains("Session not found"), "{message}");

    // The person deleted the session in Aside: that is said once, and the next message starts a new one. What a look at
    // the GOAT tools found is not said in a turn that did nothing.
    std::fs::write(dir.path().join("context.tools"), "missing").expect("tools");
    for text in ["GONE", "GONE, but named first"] {
        let (gone, updates) = client.call("session/prompt", say(&sid, text)).await;
        assert!(of_kind(&updates, "notice").is_empty(), "{updates:?}");
        let message = gone["error"]["message"].as_str().expect("error");
        assert!(message.contains("no longer exists"), "{message}");
        let (again, _) = client.call("session/prompt", say(&sid, "Again")).await;
        assert_eq!(again["result"]["stopReason"], "end_turn");
    }

    // Turn 4: cancellation (wait for started marker file, then send session/cancel).
    let (cancel_sid, _) = client.open_session(&work_dir).await;
    let prompt_id = client
        .send_request("session/prompt", say(&cancel_sid, "HANG_PLEASE"))
        .await;
    // Wait until fake child proves startup via marker file (bounded polling, no fixed sleep).
    for _ in 0..1000 {
        if started_flag.exists() {
            break;
        }
        // discipline-allow: test-fixed-sleep bounded readiness poll waiting on fake child start marker
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    assert!(started_flag.exists(), "fake child never wrote start marker");

    let cancel_req_id = client
        .send_request("session/cancel", json!({ "sessionId": cancel_sid }))
        .await;
    let mut saw_prompt_cancelled = false;
    let mut saw_cancel_ack = false;
    while !(saw_prompt_cancelled && saw_cancel_ack) {
        let msg = client.read_msg().await;
        if msg.get("id") == Some(&json!(cancel_req_id)) {
            saw_cancel_ack = true;
        } else if msg.get("id") == Some(&json!(prompt_id)) {
            assert_eq!(msg["result"]["stopReason"], "cancelled");
            saw_prompt_cancelled = true;
        }
    }

    // Delete session.
    let (del_resp, _) = client
        .call("session/delete", json!({ "sessionId": sid }))
        .await;
    assert!(del_resp.get("error").is_none());

    client.shutdown().await;

    let log_text = std::fs::read_to_string(&log_path).expect("read cli.log");
    for expected in [
        "session stop --account u0 --json ses_orphan_999",
        "--permission full-access",
        "session resume --account u0 ses_cli_001",
        "session delete --account u0 --yes --json ses_cli_001",
    ] {
        assert!(log_text.contains(expected), "{expected} in:\n{log_text}");
    }
    let told = log_text.matches("[Continuing conversation in a new session]\nUser: Check status");
    assert_eq!(told.count(), 3, "expected handoff summaries:\n{log_text}");
}

fn alive(pid: i32) -> bool {
    // SAFETY: signal zero probes only the test process.
    if unsafe { libc::kill(pid, 0) } != 0 {
        return false;
    }
    #[cfg(target_os = "linux")]
    return std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| {
        stat.rsplit_once(')')
            .is_none_or(|(_, s)| !s.starts_with(" Z "))
    });
    #[cfg(not(target_os = "linux"))]
    true
}

struct Children([i32; 2]);

impl Drop for Children {
    fn drop(&mut self) {
        for pid in self.0 {
            if std::thread::panicking() && pid > 1 && alive(pid) {
                // SAFETY: clean up only our fixture on assertion failure.
                unsafe {
                    libc::kill(pid, libc::SIGKILL);
                }
            }
        }
    }
}

async fn wait_until(mut ready: impl FnMut() -> bool) {
    let mut poll = tokio::time::interval(std::time::Duration::from_millis(20));
    tokio::time::timeout(std::time::Duration::from_secs(10), async {
        while !ready() {
            poll.tick().await;
        }
    })
    .await
    .expect("child readiness or exit");
}

#[tokio::test]
async fn process_group_stops_on_cancel_eof_and_helper_drop() {
    for action in ["cancel", "eof", "drop"] {
        let dir = tempfile::tempdir().expect("tempdir");
        let ready = dir.path().join("ready");
        let cli = write_cli(
            dir.path(),
            r#"#!/bin/sh
case "$1 $2" in
  usage*) echo '{"plan":{"slug":"free","name":"Free"}}'; exit 0 ;;
  "exec "*|"session delete") ;;
  *) exit 0 ;;
esac
sh -c 'trap "" TERM; echo "$1 $$" > "$2.tmp"; mv "$2.tmp" "$2"; exec sleep 60' sh "$$" "$(dirname "$0")/ready" &
wait
"#,
        );
        let config = cli_config(dir.path(), cli);
        let mut client = TestClient::start(config.clone());
        let helper = (action == "drop").then(|| {
            tokio::spawn(
                async move { goat2_aside_acp::cli::delete_session(&config, "ses_drop").await },
            )
        });
        let prompt = if helper.is_none() {
            let sid = client.new_session().await;
            let id = client
                .send_request("session/prompt", say(&sid, "hang"))
                .await;
            Some((sid, id))
        } else {
            None
        };
        wait_until(|| ready.exists()).await;
        let pids = std::fs::read_to_string(&ready).expect("pid pair");
        let (leader, grandchild) = pids.trim().split_once(' ').expect("two pids");
        let children = Children([leader.parse().unwrap(), grandchild.parse().unwrap()]);
        assert!(children.0.iter().all(|&pid| alive(pid)));
        if let Some(task) = helper {
            task.abort();
            assert!(task.await.expect_err("aborted").is_cancelled());
        } else if let Some((sid, id)) = prompt
            && action == "cancel"
        {
            client
                .send_request("session/cancel", json!({"sessionId":sid}))
                .await;
            loop {
                let msg = client.read_msg().await;
                if msg["id"] == id {
                    assert_eq!(msg["result"]["stopReason"], "cancelled");
                    break;
                }
            }
        }
        client.shutdown().await;
        wait_until(|| children.0.iter().all(|&pid| !alive(pid))).await;
    }
}
