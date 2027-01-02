use std::sync::Arc;

use goat2_contracts::{
    ModelSelection, RequestSecretInput, RunId, RuntimeMode, SecretRequestKindKnown, SecretScope,
    ThreadId, ThreadKind,
};

use crate::HostMcp as _;
use crate::api::{Caller, ErrorCode, McpHost, SurfaceResult};
use crate::core::commands::{NewThread, create_thread};
use crate::core::{Host, HostOptions};
use crate::engine::fake::{FakeEngine, FakeScript};
use crate::screen::login_handoff_guard::{
    SAVED_LOGIN_HANDOFF_BLOCKED_CODE, record_fill_login_attempt,
};
use crate::secrets::vault::items::{LoginPayload, VaultItem, VaultPayload};
use crate::secrets::{ManagedSecretsVault, system_clock};
use crate::stall::StallRecorder;
use crate::store::{LaneAStore, ThreadStore};

fn test_host() -> (tempfile::TempDir, Host, ThreadId, Caller) {
    let dir = tempfile::tempdir().expect("tempdir");
    let store: Arc<dyn ThreadStore> = Arc::new(LaneAStore::open(dir.path()).expect("open store").0);
    let opts = HostOptions::new(
        dir.path().to_path_buf(),
        1,
        "ui-token".into(),
        dir.path().display().to_string(),
    );
    let fake = Arc::new(FakeEngine::new(FakeScript::default()));
    let stall = StallRecorder::open(dir.path()).expect("open stall");
    let host = Host::open(opts, store, fake, stall).expect("open host");
    let card = create_thread(
        &host,
        None,
        NewThread {
            project_id: None,
            kind: ThreadKind::User,
            side_chat_of: None,
            title: "Saved login handoff guard test".into(),
            bot_id: None,
            parent: None,
            launched_by: None,
            engine: goat2_contracts::EngineConfig {
                additional_workspace_roots: None,
                interaction_mode: None,
                provider_instance_id: "codex".into(),
                model_selection: ModelSelection {
                    instance_id: "codex".into(),
                    model: "gpt-5.3-codex".into(),
                    options: None,
                },
                runtime_mode: RuntimeMode::ApprovalRequired,
                cwd: dir.path().display().to_string(),
            },
            bot_work_kind: None,
        },
    )
    .expect("create thread");
    let run_id = RunId::new("run_saved_login_guard_1");
    host.runtime_update(&card.id, |rt| {
        rt.kind = Some(ThreadKind::User);
        rt.active_run = Some(run_id.clone());
        rt.session_alive = true;
        rt.process_generation = 1;
    });
    let caller = Caller {
        process_generation: 1,
        thread_id: card.id.clone(),
        run_id,
        kind: ThreadKind::User,
    };
    (dir, host, card.id, caller)
}

#[tokio::test]
async fn handoff_create_blocks_raw_login_when_vault_matches_until_fill_login_or_explicit_reason() {
    let (dir, host, thread_id, caller) = test_host();

    let vault =
        ManagedSecretsVault::open(dir.path().join("secrets"), system_clock()).expect("open vault");
    let login = LoginPayload {
        username: "ann".into(),
        password: "unused-canary-value".into(),
        totp: None,
        previous_passwords: Vec::new(),
        custom_fields: Vec::new(),
    };
    let item = VaultItem {
        name: "acme_staging_login".to_owned(),
        domain: Some("acme-guard.example.com".to_owned()),
        access: Some(goat2_contracts::VaultAgentAccessPolicy::AskEveryTime),
        payload: VaultPayload::Login(login),
    };
    vault
        .create_item(SecretScope::Global, None, item)
        .expect("seed saved vault entry");

    // 1. Generic boilerplate reason without recent fill_login must be refused fail-closed.
    let blocked = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Acme login".into(),
                reason: "Sign in".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://acme-guard.example.com/login".into()),
                timeout_ms: Some(60_000),
                client_request_id: Some("acme-blocked-1".into()),
                wait: Some(false),
            },
        )
        .await;
    match blocked {
        SurfaceResult::Error { error } => {
            assert_eq!(error.code, ErrorCode::InvalidRequest);
            assert_eq!(error.reason, SAVED_LOGIN_HANDOFF_BLOCKED_CODE);
            assert!(error.message.contains("fillLogin"));
        }
        other => panic!("expected saved-login guard error, got {other:?}"),
    }
    assert!(
        host.store()
            .fold(&thread_id)
            .expect("fold")
            .open_requests
            .is_empty(),
        "blocked login handoff must not persist an open request"
    );

    // 2. Explicit substantive reason unlocks raw login handoff.
    let explicit = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Acme admin login".into(),
                reason: "Saved login lacks admin permissions; need org admin credentials.".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://acme-guard.example.com/login".into()),
                timeout_ms: Some(60_000),
                client_request_id: Some("acme-explicit-1".into()),
                wait: Some(false),
            },
        )
        .await;
    assert!(
        matches!(explicit, SurfaceResult::NeedsHuman { .. }),
        "explicit reason must allow login handoff, got {explicit:?}"
    );

    // 3. Recording a recent fill_login attempt unlocks even a brief reason for that thread/origin.
    record_fill_login_attempt(thread_id.as_str(), "https://acme-guard.example.com");
    let after_fill = host
        .mcp()
        .handoff_create(
            &caller,
            RequestSecretInput {
                kind: Some(SecretRequestKindKnown::Login),
                label: "Acme retry login".into(),
                reason: "Sign in".into(),
                placeholder: None,
                delivery: None,
                origin: Some("https://acme-guard.example.com/login".into()),
                timeout_ms: Some(60_000),
                client_request_id: Some("acme-after-fill-1".into()),
                wait: Some(false),
            },
        )
        .await;
    assert!(
        matches!(after_fill, SurfaceResult::NeedsHuman { .. }),
        "recent fill_login attempt must unlock login handoff, got {after_fill:?}"
    );
}
