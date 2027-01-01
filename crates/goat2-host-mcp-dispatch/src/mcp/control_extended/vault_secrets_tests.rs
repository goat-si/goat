use std::time::{Duration, Instant};

use goat2_contracts::bot::BotSessionCapabilities as Caps;
use goat2_contracts::{BotFace, BotRole, ClientFrame, ModelSelection, RuntimeMode, ThreadKind};
use serde_json::json;

use crate::api::{Caller, WsHost};
use crate::control::tests::secret_fetch::{
    SAVED, person_run, save_args, save_raw, saved_value, vault_call,
};
use crate::control::tests::{err_parts, ok_val, raise_to_full_access};
use crate::core::Host;
use crate::secrets::{AgentSaveMode, ManagedSecretsVault, system_clock};

#[tokio::test]
async fn capability_policy_fence_serializes_personal_vaults_revocation_with_vault_mutations() {
    let no_vaults = Caps {
        personal_vaults: false,
        ..Caps::PERSONAL_CAPABILITIES
    };
    let make_bot = |host: Host, user: Caller, raise_key: &'static str| async move {
        let face: BotFace =
            serde_json::from_value(json!({"shape": "circle", "color": "blue", "goat": false}))
                .unwrap();
        let model: ModelSelection =
            serde_json::from_value(json!({"instanceId": "codex", "model": "gpt-5"})).unwrap();
        let bot = crate::bot::registry::create_bot(
            &host,
            "VaultFenceBot".into(),
            "test".into(),
            face,
            model,
            BotRole::Member,
        )
        .unwrap();
        let (bot_id, bot_thread) = (bot.bot_id, bot.session_thread_id);
        raise_to_full_access(&host, &bot_thread, raise_key).await;
        let mut caller = user;
        (caller.thread_id, caller.kind) = (bot_thread.clone(), ThreadKind::Bot);
        host.runtime_update(&bot_thread, |rt| {
            rt.kind = Some(ThreadKind::Bot);
            rt.active_run = Some(caller.run_id.clone());
            rt.process_generation = caller.process_generation;
            rt.session_alive = true;
        });
        (bot_id, bot_thread, caller)
    };
    let cases = || {
        [
            (
                "secret.set",
                "CAP_FENCE_SET",
                false,
                save_args("CAP_FENCE_SET", SAVED, "cap-set"),
                "created",
            ),
            (
                "secret.rotate",
                "CAP_FENCE_ROT",
                true,
                save_args("CAP_FENCE_ROT", SAVED, "cap-rot"),
                "rotated",
            ),
            (
                "secret.delete",
                "CAP_FENCE_DEL",
                true,
                json!({"name": "CAP_FENCE_DEL", "clientRequestId": "cap-del"}),
                "deleted",
            ),
        ]
    };

    // Direction 1: `send_fence_pause` is held while revoking `personal_vaults`. An in-flight
    // vault mutation must wait on the policy read fence, observe revocation, and refuse.
    for (path, name, seeded, args, _) in cases() {
        let (host, _dir, _person, user) = person_run(RuntimeMode::FullAccess).await;
        let (bot_id, bot_thread, caller) = make_bot(host.clone(), user, "cap-raise-1").await;
        if seeded {
            save_raw(&host, name);
        }
        let expected_before = saved_value(&host, name);
        let pause = host
            .secrets_state()
            .memory()
            .send_fence_pause()
            .await
            .expect("policy pause acquired");

        let (h, c) = (host.clone(), caller.clone());
        let mut call = tokio::spawn(async move { vault_call(&h, &c, path, args).await });
        if let Ok(done) = tokio::time::timeout(Duration::from_millis(80), &mut call).await {
            panic!(
                "{path}: vault mutation finished while send_fence_pause was held: res={done:?}, saved={:?}",
                saved_value(&host, name)
            );
        }
        assert!(
            host.fence_lock(&bot_thread).try_lock().is_err(),
            "{path}: run fence should be held while blocked on policy read fence"
        );
        assert_eq!(
            saved_value(&host, name),
            expected_before,
            "{path}: vault must remain untouched while policy revocation is in flight"
        );

        crate::bot::registry::update_bot(&host, &bot_id, |b| b.capabilities = Some(no_vaults))
            .unwrap();
        drop(pause);

        let res = call.await.unwrap();
        assert_eq!(err_parts(res).1, "capability_denied", "{path}");
        assert_eq!(
            saved_value(&host, name),
            expected_before,
            "{path}: vault must stay untouched after revocation"
        );
    }

    // Direction 2: vault mutation is in flight inside `in_vault_fenced` holding the policy read
    // fence. Concurrent `UpdateBot` revoking `personal_vaults` must wait until commit finishes.
    for (path, name, seeded, args, expected_status) in cases() {
        let (host, _dir, _person, user) = person_run(RuntimeMode::FullAccess).await;
        let (bot_id, bot_thread, caller) = make_bot(host.clone(), user, "cap-raise-2").await;
        if seeded {
            save_raw(&host, name);
        }

        let ((etx, erx), (rtx, rrx)) = (std::sync::mpsc::channel(), std::sync::mpsc::channel());
        let dir_s = host.options().data_dir.join("secrets");
        let blocker = tokio::task::spawn_blocking(move || {
            let v = ManagedSecretsVault::open(dir_s, system_clock()).unwrap();
            let _ = v.save_for_agent(
                "LOCK_HOLDER",
                None,
                "holder-canary-value".into(),
                AgentSaveMode::Rotate,
                move || {
                    let _ = etx.send(());
                    let _ = rrx.recv();
                    Err(())
                },
            );
        });
        erx.recv().unwrap();

        let (h, c) = (host.clone(), caller.clone());
        let call = tokio::spawn(async move { vault_call(&h, &c, path, args).await });
        let deadline = Instant::now() + Duration::from_secs(5);
        let mut policy_held = false;
        while Instant::now() < deadline {
            if host.fence_lock(&bot_thread).try_lock().is_err()
                && tokio::time::timeout(
                    Duration::from_millis(25),
                    host.secrets_state().memory().send_fence_pause(),
                )
                .await
                .is_err()
            {
                policy_held = true;
                break;
            }
            tokio::task::yield_now().await;
        }
        assert!(
            policy_held,
            "{path}: in-flight vault mutation must hold the capability policy read fence"
        );

        let h_upd = host.clone();
        let bid = bot_id.clone();
        let mut update = tokio::spawn(async move {
            h_upd
                .command(ClientFrame::UpdateBot {
                    default_work_machine_id: None,
                    fast_routing: None,
                    cache_policy: None,
                    runtime_mode: None,
                    machine: None,
                    capabilities: Some(no_vaults),
                    req_id: format!("cap-revoke-{path}"),
                    client_request_id: format!("cap-revoke-{path}"),
                    bot_id: bid,
                    name: None,
                    purpose: None,
                    face: None,
                    default_model_selection: None,
                    instructions: None,
                    exclude_shared_memory: None,
                    final_confirm: None,
                    tools: None,
                    connectors: None,
                    approved_fallbacks: None,
                    expected_pool_owner: None,
                })
                .await
        });

        assert!(
            tokio::time::timeout(Duration::from_millis(80), &mut update)
                .await
                .is_err(),
            "{path}: UpdateBot must wait on send_fence_pause while vault commit holds read fence"
        );
        assert!(
            crate::bot::capabilities::effective_thread_capabilities(&host, &bot_thread)
                .personal_vaults,
            "{path}: personal_vaults must not flip while vault commit still holds read fence"
        );

        let _ = rtx.send(());
        blocker.await.unwrap();

        let res = call.await.unwrap();
        assert_eq!(ok_val(res)["status"], expected_status, "{path}");
        update.await.unwrap().expect("UpdateBot succeeds");
        assert!(
            !crate::bot::capabilities::effective_thread_capabilities(&host, &bot_thread)
                .personal_vaults,
            "{path}: personal_vaults revoked after in-flight commit finished"
        );
    }
}
