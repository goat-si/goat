//! Shared vectors: the Swift and Kotlin stand-ins of `resume_side_chat` run the same file.

use goat2_client_core::domains::side_chats::{
    LastSideChat, SideChatCard, SideChatState, is_empty_side_chat_page, resume_side_chat,
    shown_side_chats, side_chat_page_request,
};
use serde::Deserialize;

#[derive(Deserialize)]
struct Vectors {
    cases: Vec<Case>,
    shown: Vec<ShownCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ShownCase {
    name: String,
    parent: String,
    machine: String,
    last_id: Option<String>,
    cards: Vec<Card>,
    /// Null when the thread shows none.
    shows: Option<Vec<String>>,
    state: Option<State>,
}

#[derive(Deserialize, Clone, Copy, Default)]
#[serde(rename_all = "camelCase")]
enum State {
    #[default]
    Idle,
    NewAnswer,
    Failed,
    Working,
    NeedsYou,
}

impl From<State> for SideChatState {
    fn from(state: State) -> Self {
        match state {
            State::Idle => Self::Idle,
            State::NewAnswer => Self::NewAnswer,
            State::Failed => Self::Failed,
            State::Working => Self::Working,
            State::NeedsYou => Self::NeedsYou,
        }
    }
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
    #[serde(default)]
    state: State,
    updated_ms: Option<i64>,
}

impl From<Card> for SideChatCard {
    fn from(card: Card) -> Self {
        Self {
            id: card.id,
            machine: card.machine,
            side_chat_of: card.side_chat_of,
            is_archived: card.archived,
            has_conversation: card.conversation,
            created_ms: card.created_ms,
            state: card.state.into(),
            updated_ms: card.updated_ms,
        }
    }
}

fn vectors() -> Vectors {
    serde_json::from_str(include_str!("fixtures/side-chats.json")).expect("vectors")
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
    let vectors = vectors();
    assert!(vectors.cases.len() >= 12);
    for case in vectors.cases {
        let cards: Vec<SideChatCard> = case.cards.into_iter().map(Into::into).collect();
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

#[test]
fn the_main_thread_shows_its_side_chats() {
    let vectors = vectors();
    assert!(vectors.shown.len() >= 9);
    for case in vectors.shown {
        let cards: Vec<SideChatCard> = case.cards.into_iter().map(Into::into).collect();
        let shown = shown_side_chats(&case.parent, &case.machine, &cards, case.last_id.as_deref());
        let state = shown.as_ref().map(|shown| shown.state);
        assert_eq!(shown.map(|shown| shown.ids), case.shows, "{}", case.name);
        assert_eq!(state, case.state.map(Into::into), "{}", case.name);
    }
}
