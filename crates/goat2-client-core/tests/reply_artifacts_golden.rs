//! The cards of a bot chat's replies against the vectors that the iOS and Android tests read too.

use goat2_client_core::domains::artifacts::{
    MAX_LINKED_ARTIFACT_CARDS, ReplyArtifactCard, ReplyArtifactEntry, place_reply_artifacts,
};
use serde_json::{Value, json};

fn text(value: &Value, key: &str) -> Option<String> {
    value[key].as_str().map(str::to_owned)
}

fn entry(value: &Value) -> ReplyArtifactEntry {
    let id = text(value, "id").unwrap();
    let run_id = text(value, "runId");
    match value["type"].as_str().unwrap() {
        "reply" => ReplyArtifactEntry::Reply {
            id,
            run_id,
            markdown: text(value, "markdown").unwrap(),
        },
        _ => ReplyArtifactEntry::Call {
            id,
            run_id,
            tool_name: text(value, "toolName").unwrap(),
            input_json: text(value, "input").unwrap(),
            output_json: text(value, "output").unwrap(),
        },
    }
}

fn wire(card: &ReplyArtifactCard) -> Value {
    json!({
        "anchorId": card.anchor_id, "artifactId": card.artifact_id, "title": card.title,
        "kind": card.kind, "version": card.version, "host": card.host,
    })
}

#[test]
fn cards_follow_the_shared_vectors() {
    let vectors: Value =
        serde_json::from_str(include_str!("fixtures/reply-artifacts.json")).unwrap();
    let cases = vectors["cases"].as_array().unwrap();
    assert!(!cases.is_empty());
    for case in cases {
        let entries: Vec<_> = case["entries"]
            .as_array()
            .unwrap()
            .iter()
            .map(entry)
            .collect();
        let cards: Vec<_> = place_reply_artifacts(&entries).iter().map(wire).collect();
        assert_eq!(Value::from(cards), case["cards"], "{}", case["name"]);
    }
}

#[test]
fn a_list_of_artifacts_does_not_fill_the_chat_with_cards() {
    let markdown = (0..40)
        .map(|n| format!("- [Artifact {n}](goat-artifact://v1/art_{n:032x})\n"))
        .collect();
    let reply = ReplyArtifactEntry::Reply {
        id: "a".into(),
        run_id: None,
        markdown,
    };
    let cards = place_reply_artifacts(&[reply]);
    assert_eq!(cards.len(), MAX_LINKED_ARTIFACT_CARDS);
    assert_eq!(cards[0].title.as_deref(), Some("Artifact 0"));
}
