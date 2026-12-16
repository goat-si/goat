use super::*;
use crate::protocol::server::{HookOutputEntry, HookRunSummary};
use goat2_contracts::{CodexHookHandler, CodexHooksListEntry, CodexHooksStatus};

fn run(status: &str, texts: &[&str]) -> HookRunSummary {
    HookRunSummary {
        id: "run-1".into(),
        event_name: "sessionStart".into(),
        status: status.into(),
        status_message: None,
        entries: texts
            .iter()
            .map(|text| HookOutputEntry {
                kind: "error".into(),
                text: (*text).into(),
            })
            .collect(),
        source_path: None,
    }
}

fn hook(
    id: &str,
    event: &str,
    trust: CodexHookTrustStatus,
    enabled: bool,
    managed: bool,
) -> CodexHookMetadata {
    CodexHookMetadata {
        hook_id: id.into(),
        event_name: event.into(),
        handler: CodexHookHandler::Command {
            command: "node cli.js".into(),
            r#async: false,
        },
        matcher: None,
        timeout_sec: 15,
        status_message: None,
        additional_context_limit: None,
        source_path: "plugins/hooks.json".into(),
        source: CodexHookSource::Plugin,
        plugin_id: Some("codexclaw@codexclaw".into()),
        environment_id: None,
        display_order: 0,
        enabled,
        is_managed: managed,
        current_hash: format!("decl-{id}/content"),
        trust_status: trust,
    }
}

fn listing(hooks: Vec<CodexHookMetadata>) -> CodexHooksResult {
    CodexHooksResult {
        status: CodexHooksStatus::Ok,
        bypass_hook_trust: false,
        entries: vec![CodexHooksListEntry {
            cwd: "/workspace".into(),
            hooks,
            warnings: Vec::new(),
            errors: Vec::new(),
        }],
        message: None,
    }
}

#[test]
fn only_codex_approval_refusals_count() {
    assert!(is_approval_failure(&run(
        "failed",
        &["plugin contents changed; hook approval required"]
    )));
    assert!(is_approval_failure(&run(
        "Failed",
        &["Hook approval required"]
    )));
    assert!(!is_approval_failure(&run("failed", &["exit status 1"])));
    assert!(!is_approval_failure(&run(
        "completed",
        &["plugin contents changed; hook approval required"]
    )));
    assert!(!is_approval_failure(&run(
        "blocked",
        &["hook approval required"]
    )));
}

#[test]
fn waiting_set_keeps_enabled_unmanaged_untrusted_or_modified_hooks() {
    use CodexHookTrustStatus::{Managed, Modified, Trusted, Untrusted};
    let result = listing(vec![
        hook("a", "stop", Modified, true, false),
        hook("b", "sessionStart", Untrusted, true, false),
        hook("c", "stop", Trusted, true, false),
        hook("d", "stop", Modified, false, false),
        hook("e", "stop", Managed, true, true),
        hook("a", "stop", Modified, true, false),
    ]);
    let (hooks, signature) = waiting_set(&result);
    let ids: Vec<&str> = hooks.iter().map(|h| h.hook_id.as_str()).collect();
    assert_eq!(ids, ["a", "b"]);
    assert_eq!(signature, "a:decl-a/content|b:decl-b/content");
    let text = notice_text(&hooks);
    assert!(text.starts_with(SUMMARY_PREFIX), "{text}");
    assert!(
        text.contains("2 hooks from plugin codexclaw@codexclaw changed"),
        "{text}"
    );
    assert!(text.contains("sessionStart, stop"), "{text}");
    assert!(
        text.contains("Approve them in GOAT on a computer"),
        "{text}"
    );
    assert_eq!(waiting_set(&listing(Vec::new())).1, "");
}
