//! mhc permission prompts: an exact-shape `select` under the mhc driver opens an approval, every
//! other select stays a question, and Pi and OmO requests are projected as before.
use super::*;
use goat2_contracts::{ApprovalDecision, ProviderRequestKind, RequestKind};
use serde_json::json;

const EDIT_TITLE: &str = "Permission required: edit\n\nFile: a.txt\n\nPatterns:\n  - a.txt";
const OPTIONS: [&str; 4] = ["Allow once", "Allow always", "Deny", "Deny with feedback"];

fn opened(driver: &'static str, record: Value) -> (RequestKind, TurnItem) {
    let mut t = Translator::new(
        ThreadId::from("test"),
        "session".into(),
        driver,
        driver.into(),
    );
    t.translate(&record, "turn")
        .into_iter()
        .find_map(|event| match event {
            EngineEvent::RequestOpened { kind, item, .. } => Some((kind, *item.expect("item"))),
            _ => None,
        })
        .expect("RequestOpened")
}

fn select(title: &str, options: &[&str]) -> Value {
    json!({"type":"extension_ui_request","id":"req","method":"select","title":title,"options":options})
}

#[test]
fn mhc_permission_select_opens_an_approval() {
    let (kind, item) = opened("mhc", select(EDIT_TITLE, &OPTIONS));
    assert_eq!(kind, RequestKind::Approval);
    assert_eq!(item.title.as_deref(), Some("Permission required: edit"));
    match item.body {
        TurnItemBody::ApprovalRequest {
            request_kind,
            prompt,
            options,
            ..
        } => {
            assert_eq!(request_kind, ProviderRequestKind::FileChange);
            assert_eq!(
                prompt.as_deref(),
                Some("File: a.txt\n\nPatterns:\n  - a.txt")
            );
            assert_eq!(options, None);
        }
        other => panic!("expected ApprovalRequest, got {other:?}"),
    }
    // mhc adds a wider-scope label before "Deny" when the request has one.
    let (kind, item) = opened(
        "mhc",
        select(
            "Permission required: bash\n\nCommand: git status",
            &[
                "Allow once",
                "Allow always",
                "Allow always: git *",
                "Deny",
                "Deny with feedback",
            ],
        ),
    );
    assert_eq!(kind, RequestKind::Approval);
    assert!(matches!(
        item.body,
        TurnItemBody::ApprovalRequest {
            request_kind: ProviderRequestKind::Command,
            ..
        }
    ));
}

/// A prompt GOAT never caches offers no "for session" choice; a cacheable one keeps the default set.
#[test]
fn uncacheable_mhc_permission_offers_no_session_choice() {
    for title in [
        "Permission required: task\n\nTool: task\n\nPatterns:\n  - *",
        "Permission required: mcp_goat_goat_call\n\nTool: mcp_goat_goat_call\n\nPatterns:\n  - thread.rename",
    ] {
        let (kind, item) = opened("mhc", select(title, &OPTIONS));
        assert_eq!(kind, RequestKind::Approval, "{title:?}");
        let TurnItemBody::ApprovalRequest { options, .. } = item.body else {
            panic!("{title:?}: expected ApprovalRequest")
        };
        let decisions: Vec<_> = options
            .expect("explicit options")
            .into_iter()
            .map(|option| option.decision)
            .collect();
        assert_eq!(
            decisions,
            [
                ApprovalDecision::Accept,
                ApprovalDecision::Decline,
                ApprovalDecision::Cancel
            ],
            "{title:?}"
        );
    }
    let (_, item) = opened("mhc", select(EDIT_TITLE, &OPTIONS));
    assert!(matches!(
        item.body,
        TurnItemBody::ApprovalRequest { options: None, .. }
    ));
}

#[test]
fn mhc_selects_without_the_exact_permission_shape_stay_questions() {
    for (title, options) in [
        ("Pick a color", OPTIONS.to_vec()),
        ("Permission required: edit", vec!["Allow once", "Deny"]),
        ("Permission required: edit", OPTIONS.to_vec()),
        ("Permission required: edit\n\n \n", OPTIONS.to_vec()),
        (
            EDIT_TITLE,
            vec![
                "Allow once",
                "Allow always",
                "a",
                "b",
                "Deny",
                "Deny with feedback",
            ],
        ),
        (
            EDIT_TITLE,
            vec![
                "Allow once",
                "Allow always",
                "Deny",
                "Deny",
                "Deny with feedback",
            ],
        ),
        (
            EDIT_TITLE,
            vec!["Deny", "Allow always", "Allow once", "Deny with feedback"],
        ),
        ("Permission required: \n\nFile: a.txt", OPTIONS.to_vec()),
        ("permission required: edit", OPTIONS.to_vec()),
    ] {
        let (kind, item) = opened("mhc", select(title, &options));
        assert_eq!(kind, RequestKind::Question, "{title:?} {options:?}");
        assert!(
            matches!(item.body, TurnItemBody::UserInputRequest { .. }),
            "{title:?} {options:?}"
        );
    }
}

#[test]
fn pi_and_omo_keep_selects_as_questions_and_confirms_as_approvals() {
    for driver in ["pi", "omo"] {
        let (kind, item) = opened(driver, select(EDIT_TITLE, &OPTIONS));
        assert_eq!(kind, RequestKind::Question, "{driver}");
        match item.body {
            TurnItemBody::UserInputRequest { questions, .. } => {
                let values: Vec<_> = questions[0]
                    .options
                    .iter()
                    .map(|option| option.value.as_deref().unwrap_or_default())
                    .collect();
                assert_eq!(values, OPTIONS, "{driver}");
            }
            other => panic!("{driver}: expected UserInputRequest, got {other:?}"),
        }
        let (kind, item) = opened(
            driver,
            json!({"type":"extension_ui_request","id":"req","method":"confirm","title":"Allow edit?","message":"{\"path\":\"a.txt\"}"}),
        );
        assert_eq!(kind, RequestKind::Approval, "{driver}");
        assert!(matches!(
            item.body,
            TurnItemBody::ApprovalRequest {
                request_kind: ProviderRequestKind::FileChange,
                ..
            }
        ));
    }
}
