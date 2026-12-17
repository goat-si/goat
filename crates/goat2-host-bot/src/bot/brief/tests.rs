use super::*;

fn usage(used: u64, max: Option<u64>, compact: Option<u64>) -> ThreadTokenUsageSnapshot {
    let mut u: ThreadTokenUsageSnapshot =
        serde_json::from_value(serde_json::json!({ "usedTokens": used })).unwrap();
    u.max_tokens = max;
    u.auto_compact_threshold = compact;
    u
}

fn frozen_path(host: &Host, bot: &BotProfile) -> std::path::PathBuf {
    host.memory_service()
        .memory_root()
        .join(SESSION_MEMORY_DIR)
        .join(format!(
            "{}.json",
            goat2_memory::paths::sanitize_slug(bot.session_thread_id.as_str())
        ))
}

/// What the actor persists at an engine start: the session's frozen L1 with these
/// bot-memory lines.
fn write_frozen(host: &Host, bot: &BotProfile, engine_ref: &EngineRef, frozen_lines: &[String]) {
    let state = crate::memory::context::PersistedSessionMemoryState {
        engine_ref: engine_ref.clone(),
        frozen_l1: Some(crate::memory::context::FrozenL1Context {
            rendered: format!(
                "<goat_memory l1_hash=\"h\" scope=\"bot:{id}\">\n## Bot Memory (bots/{id}/MEMORY.md)\n{}\n</goat_memory>",
                frozen_lines.join("\n"),
                id = bot.bot_id
            ),
            l1_hash: "h".into(),
            scope: format!("bot:{}", bot.bot_id),
            sources: Vec::new(),
            bot_memory_included: true,
            exclude_shared_memory: false,
            slots: Vec::new(),
            policy: None,
        }),
        provided_receipt_recorded: false,
        recalled_chunks: Vec::new(),
        recalled_turns_count: 0,
        last_user_message: None,
    };
    let path = frozen_path(host, bot);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, serde_json::to_vec(&state).unwrap()).unwrap();
}

/// An engine start now: L1 frozen from the memory as it is.
fn freeze_now(host: &Host, bot: &BotProfile, engine_ref: &EngineRef) {
    write_frozen(
        host,
        bot,
        engine_ref,
        &l1_delivered_bot_memory_lines(host, bot),
    );
}

async fn test_host(dir: &std::path::Path) -> Host {
    test_host_with_machine(dir, None).await
}

async fn test_host_with_machine(dir: &std::path::Path, name: Option<&str>) -> Host {
    use crate::core::HostOptions;
    use crate::stall::StallRecorder;
    use std::sync::Arc;

    let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
    let host = Host::open(
        {
            let mut opts = HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into());
            opts.bot_runtime = Some(crate::BotService::FACTORY);
            opts
        },
        Arc::new(store),
        Arc::new(crate::engine::fake::FakeEngine::new(Default::default())),
        StallRecorder::open(dir).unwrap(),
    )
    .unwrap();
    if let Some(name) = name {
        host.set_machine(goat2_contracts::MachineRef {
            node_id: "desk-a".into(),
            name: name.into(),
        });
    }
    host.set_mcp_url("http://127.0.0.1:1/mcp".into());
    host.start(&[]).await.unwrap();
    host
}

mod prompts_and_memory;

mod rotation;

mod children;
