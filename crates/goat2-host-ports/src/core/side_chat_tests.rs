use super::*;
use serde_json::json;

/// A side chat reads and answers beside its parent: it never inherits the extra folders the
/// parent may write to.
#[test]
fn a_side_chat_does_not_inherit_the_parents_extra_folders() {
    let parent: ThreadCard = serde_json::from_value(json!({
        "id": "thr_1", "kind": "user", "title": "Main", "projectId": null, "botId": null,
        "parent": null, "engine": {
            "providerInstanceId": "codex",
            "modelSelection": { "instanceId": "codex", "model": "m" },
            "runtimeMode": "full-access", "cwd": "/repo",
            "additionalWorkspaceRoots": ["/private/notes"]
        },
        "status": "idle", "needsYou": null, "latestAnswerExcerpt": "", "followUpMode": "steer",
        "engineRef": null, "archivedAt": null, "updatedAt": "2026-12-01T01:00:00Z",
        "children": { "running": 0, "total": 0 }, "epoch": "e", "appliedSeq": 1, "cardSeq": 1
    }))
    .unwrap();
    assert!(parent.engine.additional_workspace_roots.is_some());
    let (_, created) = prepare_side_chat_creation(
        &parent,
        &[],
        None,
        None,
        goat2_contracts::bot::BotSessionCapabilities::PERSONAL_CAPABILITIES,
        "key".into(),
    )
    .unwrap();
    assert_eq!(created.engine.additional_workspace_roots, None);
    assert_eq!(created.engine.cwd, "/repo");
}
