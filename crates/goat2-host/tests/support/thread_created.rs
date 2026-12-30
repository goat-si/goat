//! The first log line of a thread that a test writes to the store itself.

use goat2_contracts::{
    EngineConfig, FollowUpMode, ModelSelection, RuntimeMode, ThreadCreated, ThreadKind,
};

/// A person's thread on the fake Codex engine in `/tmp`. A test replaces the fields it is about.
pub fn thread_created(title: &str) -> ThreadCreated {
    ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::User,
        title: title.into(),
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
        engine: EngineConfig {
            additional_workspace_roots: None,
            interaction_mode: None,
            provider_instance_id: "codex".into(),
            model_selection: ModelSelection {
                instance_id: "codex".into(),
                model: "test-model".into(),
                options: None,
            },
            runtime_mode: RuntimeMode::FullAccess,
            cwd: "/tmp".into(),
        },
        follow_up_mode: FollowUpMode::Steer,
        bot_work_kind: None,
        google_workspace_connectors: None,
    }
}
