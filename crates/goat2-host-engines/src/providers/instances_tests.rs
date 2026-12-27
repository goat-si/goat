//! Settings writes that change how an account's program starts (instances.rs).

use std::sync::atomic::Ordering;

use super::super::fence_support_tests::Host;
use super::*;

fn generation(id: &str) -> u64 {
    goat2_engine_codex::engine::launch_generation(id).load(Ordering::Acquire)
}

/// Only a write that changes the program, its arguments, environment or homes makes the account's
/// running Codex sessions stale.
#[tokio::test]
async fn only_a_changed_launch_moves_the_accounts_generation() {
    let dir = tempfile::tempdir().unwrap();
    let host = Host::open(dir.path());
    let id = "codex-generation";
    host.set(id, "codex", &[], &[]).await.unwrap();
    let start = generation(id);

    host.set(id, "codex", &[], &[]).await.unwrap();
    host.set(id, "codex", &[(settings::CODE_MODE, Some("off"))], &[])
        .await
        .unwrap();
    assert_eq!(
        generation(id),
        start,
        "the same program starts the same way"
    );

    host.set(
        id,
        "codex",
        &[(settings::LAUNCH_ARGS, Some("--search"))],
        &[],
    )
    .await
    .unwrap();
    assert_eq!(generation(id), start + 1);
    for (value, wanted) in [("first-key-value", 2), ("second-key-value", 3)] {
        host.set(id, "codex", &[], &[("OPENAI_API_KEY", Some(value))])
            .await
            .unwrap();
        assert_eq!(generation(id), start + wanted, "{value}");
    }

    // The account goes and one with the same id comes: its old sessions stay stale.
    host.providers.delete_instance(&host, id).unwrap();
    assert_eq!(generation(id), start + 4);

    // Another driver's account moves nothing of Codex's.
    let claude = "claude-generation";
    host.set(
        claude,
        "claudeAgent",
        &[],
        &[("SOME_NAME", Some("a-longer-value"))],
    )
    .await
    .unwrap();
    assert_eq!(generation(claude), 0);
}
