//! Shared vectors: the Swift and Kotlin stand-ins of `resume_side_chat` run the same file.

use goat2_client_core::domains::side_chats::{
    LastSideChat, SideChatCard, is_empty_side_chat_page, resume_side_chat, side_chat_page_request,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    parent: String,
    machine: String,
    last: Option<Last>,
    cards: Vec<Card>,
    resumes: Option<String>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Last {
    id: String,
    had_card: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Card {
    id: String,
    machine: String,
    side_chat_of: Option<String>,
    #[serde(default)]
    archived: bool,
    #[serde(default)]
    conversation: bool,
    created_ms: Option<i64>,
}

#[test]
fn the_group_of_the_main_thread_is_read_in_the_largest_pages() {
    assert_eq!(
        side_chat_page_request("main", Some("studio"), Some("c1")),
        serde_json::json!({"kind": "group", "groupKey": "thread:main", "filter": "all", "limit": 100, "before": "c1", "nodeId": "studio"})
    );
    assert_eq!(
        side_chat_page_request("main", None, None),
        serde_json::json!({"kind": "group", "groupKey": "thread:main", "filter": "all", "limit": 100, "before": null})
    );
    assert!(is_empty_side_chat_page("there is no such group"));
    assert!(!is_empty_side_chat_page("studio is offline or unreachable"));
}

#[test]
fn open_side_chat_goes_back_to_the_right_one() {
    let vectors: Vectors =
        serde_json::from_str(include_str!("fixtures/side-chats.json")).expect("vectors");
    assert!(vectors.cases.len() >= 12);
    for case in vectors.cases {
        let cards: Vec<SideChatCard> = case
            .cards
            .into_iter()
            .map(|card| SideChatCard {
                id: card.id,
                machine: card.machine,
                side_chat_of: card.side_chat_of,
                is_archived: card.archived,
                has_conversation: card.conversation,
                created_ms: card.created_ms,
            })
            .collect();
        let last = case.last.map(|last| LastSideChat {
            id: last.id,
            had_card: last.had_card,
        });
        assert_eq!(
            resume_side_chat(&case.parent, &case.machine, &cards, last.as_ref()),
            case.resumes,
            "{}",
            case.name
        );
    }
}
