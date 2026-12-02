use crate::api::WsHost;
use crate::core::Host;
use crate::core::HostOptions;
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::engine::{ExternalMcpTransport, ResolvedExternalMcpServer};
use crate::secrets::{ReferenceReader, SecretValue};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};
use goat2_contracts::{FollowUpMode, InputMode, ThreadId};
use goat2_contracts::{McpSecretInput, McpServerInput, SecretReference};
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

struct StaticRefReader {
    provider: String,
    reference: String,
    value: String,
}

#[async_trait::async_trait]
impl ReferenceReader for StaticRefReader {
    async fn read(&self, reference: &SecretReference) -> Result<SecretValue, ()> {
        if reference.provider == self.provider && reference.reference == self.reference {
            Ok(SecretValue::new(self.value.clone()))
        } else {
            Err(())
        }
    }
}

#[tokio::test]
async fn actor_injects_external_mcp_servers_and_binds_approval_guards_to_session_lifetime() {
    let dir = tempfile::tempdir().unwrap();
    let (store, _) = LaneAStore::open(dir.path()).unwrap();
    let store = Arc::new(store);
    let thread_id = ThreadId::new("mcp-session-thread");
    let card: goat2_contracts::ThreadCard = serde_json::from_str(include_str!(
        "../../../../../goat2-contracts/tests/fixtures/thread_card/example.json"
    ))
    .unwrap();
    store
        .create(
            &thread_id,
            goat2_contracts::ThreadCreated {
                kind: goat2_contracts::ThreadKind::User,
                title: "external mcp test".into(),
                project_id: None,
                bot_id: None,
                parent: None,
                launched_by: None,
                side_chat_of: None,
                forked_from: None,
                engine_ref: None,
                workspace: None,
                client_request_id: None,
                request_hash: None,
                engine: card.engine,
                follow_up_mode: FollowUpMode::Followup,
            },
        )
        .unwrap();

    let stored_secret = "sk-actor-stored-canary-44444";
    let ref_secret = "Bearer op-actor-ref-canary-55555";
    let fake = FakeEngine::new(FakeScript {
        auto_finish: false,
        ..FakeScript::default()
    });
    let mut options = HostOptions::new(dir.path().to_path_buf(), 1, "token".into(), "/tmp".into());
    options.secret_reader = Some(Arc::new(StaticRefReader {
        provider: "1password".into(),
        reference: "op://Vault/Mcp/actor-token".into(),
        value: ref_secret.into(),
    }));
    let host = Host::open(
        options,
        store,
        Arc::new(fake.clone()),
        StallRecorder::open(dir.path()).unwrap(),
    )
    .unwrap();
    host.start(&[]).await.unwrap();

    // Configure one stored-secret stdio server and one reference-backed HTTP server.
    let mcp_store = host.inner.mcp_servers.as_ref().unwrap();
    mcp_store
        .upsert(
            &host.inner.settings,
            "filesystem",
            McpServerInput::Stdio {
                enabled: true,
                command: "npx".into(),
                args: vec!["-y".into(), "fs-server".into()],
                env: BTreeMap::from([(
                    "API_KEY".into(),
                    McpSecretInput::Value {
                        value: stored_secret.into(),
                    },
                )]),
            },
        )
        .unwrap();
    mcp_store
        .upsert(
            &host.inner.settings,
            "linear",
            McpServerInput::Http {
                enabled: true,
                url: "https://mcp.linear.app/sse".into(),
                headers: BTreeMap::from([(
                    "Authorization".into(),
                    McpSecretInput::Reference {
                        reference: SecretReference {
                            provider: "1password".into(),
                            reference: "op://Vault/Mcp/actor-token".into(),
                        },
                    },
                )]),
            },
        )
        .unwrap();

    // Before session start, neither secret is registered in ApprovalValues.
    assert_eq!(
        host.inner.approval_values.redact(stored_secret),
        stored_secret
    );
    assert_eq!(host.inner.approval_values.redact(ref_secret), ref_secret);

    // Send an input so the actor starts an engine session.
    host.command(goat2_contracts::ClientFrame::SendInput {
        req_id: "mcp-send-1".into(),
        client_request_id: "mcp-input-1".into(),
        thread_id: thread_id.clone(),
        text: "hello".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();

    tokio::time::timeout(Duration::from_secs(5), async {
        while !fake.turn_attempts().iter().any(|(id, _)| id == &thread_id) {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("engine session should start and accept turn");

    // FakeEngine received both resolved external MCP servers in SessionSpec.
    let starts = fake.start_external_mcp_servers();
    assert_eq!(starts.len(), 1);
    assert_eq!(
        starts[0],
        vec![
            ResolvedExternalMcpServer {
                name: "filesystem".into(),
                provider_name: "filesystem_goat".into(),
                transport: ExternalMcpTransport::Stdio {
                    command: "npx".into(),
                    args: vec!["-y".into(), "fs-server".into()],
                    env: BTreeMap::from([("API_KEY".into(), stored_secret.into())]),
                },
            },
            ResolvedExternalMcpServer {
                name: "linear".into(),
                provider_name: "linear_goat".into(),
                transport: ExternalMcpTransport::Http {
                    url: "https://mcp.linear.app/sse".into(),
                    headers: BTreeMap::from([("Authorization".into(), ref_secret.into())]),
                },
            },
        ]
    );

    // While the session is alive, ApprovalValues scrubs both resolved secrets.
    assert_eq!(
        host.inner
            .approval_values
            .redact(&format!("env={stored_secret} hdr={ref_secret}")),
        "env=[REDACTED] hdr=[REDACTED]"
    );

    // Finish the running turn cleanly, then stop the engine session (simulated engine exit ->
    // drop_session) and verify the guards drop immediately.
    assert!(fake.finish_turn(&thread_id, "done"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .runtime_of(&thread_id)
            .is_some_and(|rt| rt.active_run.is_some())
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("first turn should finish cleanly");
    assert!(fake.crash(&thread_id, "process ended"));
    tokio::time::timeout(Duration::from_secs(5), async {
        while host
            .runtime_of(&thread_id)
            .is_some_and(|rt| rt.session_alive)
        {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("session should drop after engine exit");

    assert_eq!(
        host.inner.approval_values.redact(stored_secret),
        stored_secret,
        "stored secret guard must drop when session stops"
    );
    assert_eq!(
        host.inner.approval_values.redact(ref_secret),
        ref_secret,
        "reference secret guard must drop when session stops"
    );

    // A failed engine start must also release guards immediately (never leak registrations).
    fake.set_script(FakeScript {
        auto_finish: false,
        fail_start: Some("boom".into()),
        ..FakeScript::default()
    });
    host.command(goat2_contracts::ClientFrame::SendInput {
        req_id: "mcp-send-2".into(),
        client_request_id: "mcp-input-2".into(),
        thread_id: thread_id.clone(),
        text: "trigger failed start".into(),
        mode: InputMode::Followup,
        attachments: None,
        workspace_strategy: None,
    })
    .await
    .unwrap();
    tokio::time::timeout(Duration::from_secs(5), async {
        loop {
            if let Some(card) = host.store().card(&thread_id)
                && card.status == goat2_contracts::ThreadStatus::NeedsYou
            {
                break;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("failed start should settle with a resend request");

    assert_eq!(
        host.inner.approval_values.redact(stored_secret),
        stored_secret,
        "failed start must not retain approval secret guards"
    );
    assert_eq!(
        host.inner.approval_values.redact(ref_secret),
        ref_secret,
        "failed start must not retain reference secret guards"
    );

    host.shutdown().await;
}
