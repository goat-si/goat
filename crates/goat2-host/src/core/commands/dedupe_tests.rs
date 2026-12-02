use goat2_contracts::ThreadId;
use serde_json::Value;

use crate::api::{Command, CommandReply, CommandValue, Reason, command_error};
use crate::core::Host;
use crate::core::actor::Refusal;

use super::dedupe::{
    DedupeCache, DedupeEntry, Executed, RebuiltInput, Refused, args_of, dedupe_args,
    passing_refusal, with_saved_path, without_saved_path,
};
use super::providers::registry_refusal;

#[tokio::test]
async fn inventory_read_reserves_without_caching_a_reply() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"list_worktrees", "reqId":"r", "clientRequestId":"inventory-key"
    }))
    .unwrap();
    // P5-W: the read answers now (no project: an empty inventory); its key is still only
    // reserved, never a cached reply.
    let answer = host.command(frame).await.unwrap();
    assert!(
        answer
            .worktree_inventory
            .is_some_and(|i| i.worktrees.is_empty())
    );
    let entry = host
        .inner
        .dedupe
        .lock()
        .unwrap()
        .get("inventory-key")
        .unwrap();
    assert!(entry.rerun);
    assert!(
        entry.reply.is_ok(),
        "reads must not retain the refusal as a cached reply"
    );
}

#[tokio::test]
async fn computer_use_apps_read_reserves_key_without_caching_the_refusal() {
    use crate::api::WsHost;
    use crate::core::HostOptions;
    use crate::engine::fake::{FakeEngine, FakeScript};
    use crate::stall::StallRecorder;
    use crate::store::LaneAStore;
    use std::sync::Arc;
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let host = Host::open(
        HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into()),
        Arc::new(store),
        Arc::new(FakeEngine::new(FakeScript::default())),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    let frame: Command = serde_json::from_value(serde_json::json!({
        "type":"list_computer_use_apps", "reqId":"r", "clientRequestId":"apps-key", "threadId":"t"
    }))
    .unwrap();
    for _ in 0..2 {
        assert_eq!(
            host.command(frame.clone()).await.unwrap_err().reason,
            "not_available"
        );
        let entry = host.inner.dedupe.lock().unwrap().get("apps-key").unwrap();
        assert!(entry.rerun);
        assert!(entry.reply.is_ok(), "a read must not cache its refusal");
    }
}

/// C5-36 review P1: a start recovered from the log after a restart matches a resend only when
/// its attachments are the same too.
#[test]
fn a_recovered_start_matches_only_the_same_attachments() {
    let file = |id: &str| -> goat2_contracts::ChatAttachment {
        serde_json::from_value(serde_json::json!({"type":"file","id":id,"name":"n.txt",
            "mimeType":"text/plain","sizeBytes":3}))
        .unwrap()
    };
    let entry = |files: Vec<goat2_contracts::ChatAttachment>| DedupeEntry {
        args: None,
        rebuilt: Some(RebuiltInput {
            thread_id: "t".into(),
            text: "hi".into(),
            attachments: files,
            first_input: true,
            project_id: None,
        }),
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    let start = |files: Option<Vec<goat2_contracts::ChatAttachment>>| -> Command {
        let mut v = serde_json::json!({"type":"start_thread","reqId":"r","clientRequestId":"k",
            "kind":"user","text":"hi"});
        if let Some(files) = files {
            v["attachments"] = serde_json::to_value(files).unwrap();
        }
        serde_json::from_value(v).unwrap()
    };
    let args = serde_json::Value::Null;
    assert!(entry(vec![]).matches(&start(None), &args));
    assert!(entry(vec![]).matches(&start(Some(vec![])), &args));
    assert!(!entry(vec![]).matches(&start(Some(vec![file("a")])), &args));
    assert!(entry(vec![file("a")]).matches(&start(Some(vec![file("a")])), &args));
    assert!(!entry(vec![file("a")]).matches(&start(Some(vec![file("b")])), &args));
    assert!(!entry(vec![file("a")]).matches(&start(None), &args));
}

/// Lane C review on be147f7: a save's cached reply holds no path; a replay rebuilds it from the
/// retry's arguments.
#[test]
fn a_cached_save_reply_keeps_no_path_and_a_replay_rebuilds_it() {
    let reply: CommandReply = Ok(CommandValue {
        workspace_file_written: Some(goat2_contracts::workspace_files::WorkspaceFileWritten {
            relative_path: "notes/PATH-SENTINEL.md".into(),
            version: Some("sha256:x".into()),
        }),
        ..Default::default()
    });
    let cached = without_saved_path(&reply);
    assert!(!format!("{cached:?}").contains("PATH-SENTINEL"));
    let retry: Command = serde_json::from_value(serde_json::json!({"type":"workspace_write_file",
        "reqId":"r","clientRequestId":"k","cwd":"/w","relativePath":"notes/./PATH-SENTINEL.md",
        "contents":"x"}))
    .unwrap();
    let replayed = with_saved_path(cached, &retry).unwrap();
    assert_eq!(
        replayed.workspace_file_written.unwrap().relative_path,
        "notes/PATH-SENTINEL.md"
    );
}

/// Lane C review on 887b576: a file save's dedupe entry keeps a digest, never the contents.
#[test]
fn a_file_save_is_kept_only_as_a_keyed_digest() {
    let save = |contents: &str| -> Command {
        serde_json::from_value(
            serde_json::json!({"type":"workspace_write_file","reqId":"r",
            "clientRequestId":"k","cwd":"/w","relativePath":"a.txt","contents":contents}),
        )
        .unwrap()
    };
    let kept = dedupe_args(&save("CONTENTS-SENTINEL-1"));
    assert!(kept.is_string(), "{kept}");
    assert!(!kept.to_string().contains("CONTENTS-SENTINEL-1"));
    assert_eq!(kept, dedupe_args(&save("CONTENTS-SENTINEL-1")));
    assert_ne!(kept, dedupe_args(&save("CONTENTS-SENTINEL-2")));
}

fn respond(secret: &str) -> Command {
    Command::ProviderAuthRespond {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "codex".into(),
        flow_id: "flow-1".into(),
        interaction_id: "creds-1".into(),
        response: goat2_contracts::ProviderAuthResponse::Credentials {
            values: [("apiKey".to_owned(), secret.to_owned())].into(),
        },
    }
}

#[test]
fn a_sign_in_answer_is_kept_only_as_a_keyed_digest() {
    let kept = dedupe_args(&respond("sk-SECRET-1"));
    let Value::String(digest) = &kept else {
        panic!("not a digest: {kept}");
    };
    assert_eq!(digest.len(), 64);
    assert!(digest.chars().all(|c| c.is_ascii_hexdigit()));
    assert!(!kept.to_string().contains("sk-SECRET-1"));
    // A retry matches; another answer does not.
    assert_eq!(kept, dedupe_args(&respond("sk-SECRET-1")));
    assert_ne!(kept, dedupe_args(&respond("sk-SECRET-2")));
    // Not a bare hash of the arguments: the per-process key is mixed in.
    use sha2::Digest;
    let bare = sha2::Sha256::digest(serde_json::to_vec(&args_of(&respond("sk-SECRET-1"))).unwrap());
    let bare: String = bare.iter().map(|b| format!("{b:02x}")).collect();
    assert_ne!(digest, &bare);
}

#[test]
fn environment_values_are_kept_only_as_a_keyed_digest() {
    let frame = |value: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "codex-2".into(),
        driver: "codex".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: Default::default(),
        environment: vec![goat2_contracts::ProviderEnvironmentPatch {
            name: "MY_TOKEN".into(),
            value: value.map(str::to_owned),
            sensitive: None,
        }],
    };
    let kept = dedupe_args(&frame(Some("tok-SECRET-1")));
    assert!(kept.is_string(), "a digest: {kept}");
    assert!(!kept.to_string().contains("tok-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("tok-SECRET-2"))));
    // A removal carries no value: kept as is.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn antigravity_config_api_key_is_kept_only_as_a_keyed_digest() {
    let frame = |api_key: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "antigravity".into(),
        driver: "antigravity".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: goat2_contracts::ProviderConfigPatch(
            [(
                crate::providers::settings::API_KEY.to_owned(),
                api_key.map(str::to_owned),
            )]
            .into(),
        ),
        environment: Vec::new(),
    };
    let kept = dedupe_args(&frame(Some("AIza-SECRET-1")));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("AIza-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("AIza-SECRET-2"))));
    // Clearing apiKey carries no secret value: kept as object.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn opencode_config_server_password_is_kept_only_as_a_keyed_digest() {
    let frame = |password: Option<&str>| Command::SetProviderInstance {
        req_id: "r".into(),
        client_request_id: "k".into(),
        instance_id: "opencode".into(),
        driver: "opencode".into(),
        acp_agent_id: None,
        enabled: true,
        display_name: None,
        config: goat2_contracts::ProviderConfigPatch(
            [
                (
                    crate::providers::settings::SERVER_URL.to_owned(),
                    Some("http://127.0.0.1:4096".to_owned()),
                ),
                (
                    crate::providers::settings::SERVER_PASSWORD.to_owned(),
                    password.map(str::to_owned),
                ),
            ]
            .into(),
        ),
        environment: Vec::new(),
    };
    let kept = dedupe_args(&frame(Some("opencode-pw-SECRET-1")));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("opencode-pw-SECRET-1"));
    assert_ne!(kept, dedupe_args(&frame(Some("opencode-pw-SECRET-2"))));
    // Clearing serverPassword carries no secret value: kept as object.
    assert!(dedupe_args(&frame(None)).is_object());
}

#[test]
fn upsert_mcp_server_secrets_are_kept_only_as_a_keyed_digest() {
    let frame = |token: &str| Command::UpsertMcpServer {
        req_id: "r".into(),
        client_request_id: "k".into(),
        name: "linear".into(),
        server: goat2_contracts::McpServerInput::Http {
            enabled: true,
            url: "https://mcp.linear.app/sse".into(),
            headers: std::collections::BTreeMap::from([(
                "Authorization".into(),
                goat2_contracts::McpSecretInput::Value {
                    value: token.into(),
                },
            )]),
        },
    };
    let kept = dedupe_args(&frame("Bearer MCP-SECRET-CANARY-1"));
    assert!(kept.is_string(), "expected keyed digest, got {kept}");
    assert!(!kept.to_string().contains("MCP-SECRET-CANARY-1"));
    assert_ne!(kept, dedupe_args(&frame("Bearer MCP-SECRET-CANARY-2")));
}

/// P3-T: the dedupe reruns only a refusal marked passing. The refusals given after work was
/// done (the terminal UI failing to open once the engine session stopped, a registry answer
/// that does not fit the wire, which can follow an install) are unmarked and replayed
/// although their reason is `not_available`; the TUI hold, the child budget and the registry
/// index refresh are marked and run again. The mark never changes the wire error.
#[test]
fn only_a_refusal_marked_passing_runs_again() {
    use crate::core::actor::{TUI_HOLDS, TUI_OPEN_FAILED};
    use crate::engine::acp::{REGISTRY_SHAPE_MISMATCH, RegistryRefusal};
    use goat2_engine_acp::registry::RegistryError;
    use goat2_engine_acp::registry::contracts::AcpRegistryOperationErrorReason as Why;

    let replayed: [Executed; 2] = [
        Err(Refusal::new(Reason::NotAvailable, TUI_OPEN_FAILED).into()),
        Err(registry_refusal(RegistryRefusal::ShapeMismatch)),
    ];
    for executed in &replayed {
        assert!(!passing_refusal(executed), "{executed:?}");
    }
    let Err(mismatch) = &replayed[1] else {
        unreachable!()
    };
    assert_eq!(
        mismatch.error,
        command_error(Reason::NotAvailable, REGISTRY_SHAPE_MISMATCH)
    );

    let rerun: [Executed; 3] = [
        Err(Refusal::passing(Reason::NotAllowed, TUI_HOLDS).into()),
        Err(Refused::passing(
            Reason::ChildBudget,
            crate::core::HostOptions::new(
                std::path::PathBuf::new(),
                1,
                String::new(),
                String::new(),
            )
            .child_budget_message(),
        )),
        Err(registry_refusal(RegistryRefusal::Failed(
            RegistryError::new(Why::RegistryUnavailable, "the index could not be fetched"),
        ))),
    ];
    for executed in &rerun {
        assert!(passing_refusal(executed), "{executed:?}");
    }
    let Err(hold) = &rerun[0] else { unreachable!() };
    assert_eq!(hold.error, command_error(Reason::NotAllowed, TUI_HOLDS));
}

#[test]
fn fork_reconciliation_is_not_a_passing_refusal() {
    let refusal = Refused::fork_reconcile(command_error(Reason::Internal, "append failed"));
    assert!(!passing_refusal(&Err(refusal.clone())));
    assert!(refusal.reconcile_fork);
    assert_eq!(refusal.error.reason, "unknown_outcome");
    assert!(refusal.error.retryable);
}

#[test]
fn dedupe_cache_evicts_lru_without_cliff_clear() {
    let mut cache = DedupeCache::with_capacity(4);
    let entry = |tag: &str| DedupeEntry {
        args: Some(serde_json::json!(tag)),
        rebuilt: None,
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    for key in ["k1", "k2", "k3", "k4"] {
        cache.insert(key.into(), entry(key));
    }
    assert_eq!(cache.len(), 4);
    // Touch k1 so k2 becomes the least recently used entry.
    assert!(cache.get("k1").is_some());
    cache.insert("k5".into(), entry("k5"));
    assert_eq!(cache.len(), 4);
    assert!(cache.contains_key("k1"), "recently accessed entry kept");
    assert!(!cache.contains_key("k2"), "oldest unused entry evicted");
    assert!(cache.contains_key("k3"));
    assert!(cache.contains_key("k4"));
    assert!(cache.contains_key("k5"));

    // Sustained overflow keeps the most recent 4 entries instead of clearing all.
    for i in 0..100 {
        let key = format!("seq-{i}");
        cache.insert(key.clone(), entry(&key));
    }
    assert_eq!(cache.len(), 4);
    for i in 96..100 {
        assert!(cache.contains_key(&format!("seq-{i}")));
    }
}

#[test]
fn rebuilt_dedupe_entry_matches_original_send_and_rejects_mismatched_args() {
    let thread_id = ThreadId::new("thr-1");
    let entry = DedupeEntry {
        args: None,
        rebuilt: Some(RebuiltInput {
            thread_id: thread_id.clone(),
            text: "hello".into(),
            attachments: Vec::new(),
            first_input: true,
            project_id: None,
        }),
        reply: Ok(CommandValue {
            thread_id: Some(thread_id.clone()),
            input_id: Some(goat2_contracts::InputId::new("in-1")),
            ..Default::default()
        }),
        rerun: false,
    };
    let same_send = Command::SendInput {
        req_id: "r1".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
        text: "hello".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    };
    let diff_text = Command::SendInput {
        req_id: "r2".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
        text: "other".into(),
        mode: goat2_contracts::InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    };
    let diff_cmd = Command::StopThread {
        req_id: "r3".into(),
        client_request_id: "c1".into(),
        thread_id: thread_id.clone(),
    };
    let dummy = serde_json::Value::Null;
    assert!(entry.matches(&same_send, &dummy));
    assert!(!entry.matches(&diff_text, &dummy));
    assert!(!entry.matches(&diff_cmd, &dummy));

    // Explicit args: None without rebuilt metadata stays preserved as wildcard.
    let wildcard = DedupeEntry {
        args: None,
        rebuilt: None,
        reply: Ok(CommandValue::default()),
        rerun: false,
    };
    assert!(wildcard.matches(&diff_cmd, &dummy));
}
