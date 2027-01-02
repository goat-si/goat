//! The checks of an agent's own questions (`goat_ask`, path `request.ask`), moved from goat2-host
//! `bot/asks.rs` (PART_HOT Wave 2 W2-ports): the MCP router checks the arguments before the host
//! records the card.

use crate::api::{AskKind, RequestAskArgs};

pub const MAX_QUESTIONS: usize = 4;
pub const MIN_OPTIONS: usize = 2;
pub const MAX_OPTIONS: usize = 4;
pub const HEADER_MAX_CHARS: usize = 12;

/// `expiresAt` of `goat_ask`: RFC 3339 in the future, normalized to UTC.
pub fn expiry(text: &str) -> Result<String, String> {
    let at = chrono::DateTime::parse_from_rfc3339(text)
        .map_err(|_| format!("expiresAt {text:?} is not an RFC 3339 time"))?
        .with_timezone(&chrono::Utc);
    if at <= chrono::Utc::now() {
        return Err("expiresAt is in the past".into());
    }
    Ok(at.to_rfc3339_opts(chrono::SecondsFormat::Millis, true))
}

/// Check `goat_ask` arguments beyond the schema.
pub fn check(a: &RequestAskArgs) -> Result<(), String> {
    if let Some(rec) = &a.recommended {
        if a.kind != AskKind::Decision {
            return Err(
                "recommended is for a decision; mark a question's option label instead".into(),
            );
        }
        if !a.options.iter().any(|o| &o.id == rec) {
            return Err(format!("recommended {rec:?} is not one of the option ids"));
        }
    }
    if a.kind == AskKind::Question && !a.options.is_empty() {
        return Err(
            "top-level options are for a decision; put question choices in questions[].options"
                .into(),
        );
    }
    if let Some(at) = &a.expires_at {
        expiry(at)?;
    }
    let mut ids = std::collections::HashSet::new();
    for o in &a.options {
        if !ids.insert(o.id.as_str()) {
            return Err(format!("option id {:?} is used twice", o.id));
        }
    }
    if a.questions.is_empty() {
        return Ok(());
    }
    if a.kind != AskKind::Question {
        return Err("questions go with kind question".into());
    }
    if a.questions.len() > MAX_QUESTIONS {
        return Err(format!("at most {MAX_QUESTIONS} questions"));
    }
    let mut qids = std::collections::HashSet::new();
    for q in &a.questions {
        if q.id.trim().is_empty() || !qids.insert(q.id.as_str()) {
            return Err(format!("question id {:?} is empty or used twice", q.id));
        }
        if q.question.trim().is_empty() {
            return Err(format!("question {:?} has no text", q.id));
        }
        if q.header.chars().count() > HEADER_MAX_CHARS {
            return Err(format!(
                "question {:?}: header is longer than {HEADER_MAX_CHARS} characters",
                q.id
            ));
        }
        if !(MIN_OPTIONS..=MAX_OPTIONS).contains(&q.options.len()) {
            return Err(format!(
                "question {:?}: give {MIN_OPTIONS} to {MAX_OPTIONS} options",
                q.id
            ));
        }
        let mut labels = std::collections::HashSet::new();
        for o in &q.options {
            if o.label.trim().is_empty() || !labels.insert(loose(&o.label)) {
                return Err(format!(
                    "question {:?}: option labels must be distinct",
                    q.id
                ));
            }
        }
    }
    Ok(())
}

/// v1 matchingOption's comparison: case, surrounding space and Unicode form ignored.
pub fn loose(s: &str) -> String {
    s.trim().to_lowercase()
}

use goat2_contracts::{
    ItemId, RequestId, RequestKind, RequestOpened, RunId, ThreadId, TurnItem, TurnItemBody,
    TurnItemStatus, UserInputQuestion,
};
use serde_json::Value;

/// Stable decision/pending item id for a thread request.
pub fn decision_item_id(thread: &ThreadId, r: &RequestOpened) -> String {
    request_item_id(thread, &r.kind, &r.request_id)
}

/// [decision_item_id] of a request known by its kind and id alone.
pub fn request_item_id(thread: &ThreadId, kind: &RequestKind, request: &RequestId) -> String {
    let source = if *kind == RequestKind::Decision {
        "decision"
    } else {
        "pending"
    };
    format!("{source}:{thread}:{request}")
}

/// An agent's own request (answered as an input, kept across restarts): typed by its origin
/// (owner ruling I-8: never an id prefix or a null runId).
pub fn is_agent_ask(r: &goat2_contracts::RequestOpened) -> bool {
    matches!(r.origin, Some(goat2_contracts::RequestOrigin::Agent))
}

/// The request's expiry time has passed.
pub fn expired(r: &goat2_contracts::RequestOpened) -> bool {
    r.expires_at
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .is_some_and(|at| at <= chrono::Utc::now())
}

/// Expiry check honoring restart-frozen question deadlines (with 2-minute post-reattach grace).
pub fn expired_with_clock_freeze(
    thread: &ThreadId,
    r: &goat2_contracts::RequestOpened,
    data_dir: &std::path::Path,
    now_ms: i64,
) -> bool {
    let Some(orig_ms) = r
        .expires_at
        .as_deref()
        .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
        .map(|dt| dt.timestamp_millis())
    else {
        return false;
    };
    let item = decision_item_id(thread, r);
    let effective =
        goat2_host_kit::question_lifecycle::QuestionClockFreeze::effective_deadline_if_present(
            data_dir, &item, orig_ms,
        );
    effective <= now_ms
}

/// Collects `(decision_item_id, expires_at_ms)` pairs from open requests for restart clock freeze.
pub fn open_question_deadlines(
    thread: &ThreadId,
    open_requests: &[RequestOpened],
) -> Vec<(String, i64)> {
    open_requests
        .iter()
        .filter_map(|r| {
            let ms = r
                .expires_at
                .as_deref()
                .and_then(|t| chrono::DateTime::parse_from_rfc3339(t).ok())
                .map(|dt| dt.timestamp_millis())?;
            Some((decision_item_id(thread, r), ms))
        })
        .collect()
}

/// The waiting item for an agent's questions.
pub fn question_item(
    thread: &ThreadId,
    run: &RunId,
    request: &RequestId,
    questions: Vec<UserInputQuestion>,
) -> TurnItem {
    let now = goat2_host_kit::util::now_rfc3339();
    TurnItem {
        id: ItemId::new(format!("item_{}", request.as_str())),
        thread_id: thread.clone(),
        run_id: Some(run.clone()),
        provider_thread_id: None,
        provider_turn_id: None,
        native_item_ref: None,
        parent_item_id: None,
        ordinal: 0,
        status: TurnItemStatus::Completed,
        title: None,
        started_at: Some(now.clone()),
        completed_at: Some(now.clone()),
        updated_at: now,
        body: TurnItemBody::UserInputRequest {
            restart_message_eligible: None,
            request_id: request.clone(),
            questions,
        },
    }
}

/// An answer as text. An agent may answer with a number, true or false, or an object of its own.
fn answer_words(v: &Value) -> Option<String> {
    match v {
        Value::Null => None,
        Value::String(s) => Some(s.clone()),
        Value::Bool(_) | Value::Number(_) => Some(v.to_string()),
        Value::Array(items) => {
            let words: Vec<String> = items.iter().filter_map(answer_words).collect();
            (!words.is_empty()).then(|| words.join(", "))
        }
        Value::Object(map) => match map.get("answers") {
            Some(answers) => answer_words(answers),
            None => (!map.is_empty()).then(|| v.to_string()),
        },
    }
}

/// An agent's own question that is only its summary: it has no waiting item, so nobody was given a
/// question id to answer by.
pub fn asks_without_questions(r: &RequestOpened) -> bool {
    is_agent_ask(r) && r.kind == RequestKind::Question && r.item_id.is_none() && r.item.is_none()
}

/// The words in answers that no question explains. Several answers keep their names. One alone goes
/// without, because phones name it by the request's id.
pub fn words_without_questions(answers: &serde_json::Map<String, Value>) -> Option<String> {
    let mut words: Vec<(&String, String)> = answers
        .iter()
        .filter_map(|(name, answer)| Some((name, answer_words(answer)?)))
        .filter(|(_, words)| !words.trim().is_empty())
        .collect();
    if words.len() < 2 {
        return words.pop().map(|(_, only)| only);
    }
    let named: Vec<String> = words
        .iter()
        .map(|(name, words)| format!("{name}: {words}"))
        .collect();
    Some(named.join(", "))
}

const NOTE: &str = "\n- note: ";

/// What an answerer added to an answer, on its own line.
fn note_line(note: Option<&str>) -> String {
    note.filter(|n| !n.trim().is_empty())
        .map(|n| format!("{NOTE}{n}"))
        .unwrap_or_default()
}

/// The words that answer a question without questions, and what the answerer added to them.
pub fn words_with_note(words: &str, note: Option<&str>) -> String {
    format!("{words}{}", note_line(note))
}

/// A recorded answer to a question without questions, for the history: the words and what was added,
/// each once. The text holds both, or the same words when a phone sent them twice. In a log from
/// before that, an agent's text is its reason alone.
pub fn recorded_words(
    answers: &serde_json::Map<String, Value>,
    text: Option<&str>,
) -> Option<String> {
    let Some(words) = words_without_questions(answers) else {
        return text.map(str::to_owned);
    };
    match text {
        Some(text)
            if text.trim() == words.trim()
                || text
                    .strip_prefix(words.as_str())
                    .is_some_and(|rest| rest.starts_with(NOTE)) =>
        {
            Some(text.to_owned())
        }
        _ => Some(words_with_note(&words, text)),
    }
}

/// The answer input's text: one line per question, in the order asked.
pub fn answers_text(
    questions: &[UserInputQuestion],
    answers: &serde_json::Map<String, Value>,
    note: Option<&str>,
) -> String {
    let mut lines: Vec<String> = questions
        .iter()
        .map(|q| {
            let answer = answers
                .get(&q.id)
                .and_then(answer_words)
                .unwrap_or_else(|| "(no answer)".to_owned());
            format!("\n- {}: {}", q.question, answer)
        })
        .collect();
    lines.push(note_line(note));
    lines.concat()
}

/// What the asking thread is told (v1 `goatclaw/DecisionInbox.ts:480` delivery:
/// "Decision answered: <title> / Decision id / Answer / Answered by"). A dismissed ask is told
/// as withdrawn, which v1 reads as no (`goatclaw/RoleTemplates.ts:54`).
pub fn delivery_text(
    request: &goat2_contracts::RequestOpened,
    thread: &ThreadId,
    answer: Option<&str>,
    answered_by: Option<&str>,
    expired: bool,
) -> String {
    let id = decision_item_id(thread, request);
    let by = answered_by.unwrap_or("the person");
    if expired {
        return format!(
            "Decision expired: {}\nDecision id: {id}\nNobody answered before it expired. An expired item means no.",
            request.summary
        );
    }
    match answer {
        Some(answer) => {
            // A multi-question answer is one line per question below the label.
            let sep = if answer.starts_with('\n') { "" } else { " " };
            format!(
                "Decision answered: {}\nDecision id: {id}\nAnswer:{sep}{answer}\nAnswered by: {by}",
                request.summary
            )
        }
        None => format!(
            "Decision withdrawn: {}\nDecision id: {id}\n{by} dismissed it without answering. A withdrawn item means no.",
            request.summary
        ),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::UserInputOption;

    fn q(id: &str, labels: &[&str]) -> UserInputQuestion {
        UserInputQuestion {
            id: id.into(),
            header: "Pick".into(),
            question: format!("{id}?"),
            options: labels
                .iter()
                .map(|l| UserInputOption {
                    label: (*l).into(),
                    description: "d".into(),
                    value: None,
                    preview: None,
                })
                .collect(),
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        }
    }

    fn ask(questions: Vec<UserInputQuestion>) -> RequestAskArgs {
        RequestAskArgs {
            kind: AskKind::Question,
            summary: "s".into(),
            detail: None,
            options: Vec::new(),
            recommended: None,
            questions,
            expires_at: None,
            non_blocking: None,
            client_request_id: None,
        }
    }

    #[test]
    fn question_rejects_top_level_options() {
        let mut a = ask(Vec::new());
        a.options = vec![
            crate::api::DecisionOption {
                id: "edit".into(),
                label: "I have edits".into(),
                consequence: "Wait for edits".into(),
            },
            crate::api::DecisionOption {
                id: "ok".into(),
                label: "Looks good".into(),
                consequence: "Proceed as proposed".into(),
            },
        ];
        let err = check(&a).unwrap_err();
        assert!(
            err.contains("questions[].options"),
            "unexpected error: {err}"
        );
    }

    #[test]
    fn limits() {
        assert!(
            check(&ask(vec![
                q("a", &["x", "y"]),
                q("b", &["x", "y", "z", "w"])
            ]))
            .is_ok()
        );
        assert!(check(&ask(vec![q("a", &["x"])])).is_err());
        assert!(check(&ask(vec![q("a", &["x", "X "])])).is_err());
        assert!(check(&ask(vec![q("a", &["x", "y"]), q("a", &["x", "y"])])).is_err());
        assert!(
            check(&ask((0..5)
                .map(|i| q(&i.to_string(), &["x", "y"]))
                .collect()))
            .is_err()
        );
    }

    #[test]
    fn answers_in_question_order() {
        let qs = vec![q("scope", &["Unit", "E2E"]), q("pr", &["One", "Many"])];
        let mut answers = serde_json::Map::new();
        answers.insert("pr".into(), Value::Array(vec!["One".into()]));
        answers.insert("scope".into(), serde_json::json!({"answers": ["Unit"]}));
        assert_eq!(
            answers_text(&qs, &answers, None),
            "\n- scope?: Unit\n- pr?: One"
        );
    }

    /// What had no words before was told as "(no answer)", also for a question with an id.
    #[test]
    fn a_number_answers_a_named_question_too() {
        let qs = ["n", "many", "own", "none"].map(|id| q(id, &["x", "y"]));
        let answers = serde_json::json!({
            "n": 7, "many": ["a", 1, true, null], "own": {"w": 1}, "none": null,
        });
        assert_eq!(
            answers_text(&qs, answers.as_object().unwrap(), None),
            "\n- n?: 7\n- many?: a, 1, true\n- own?: {\"w\":1}\n- none?: (no answer)"
        );
    }

    #[test]
    fn a_recorded_answer_without_questions_shows_words_and_note_once() {
        let answers = serde_json::json!({"name": ["Canary", "Nightly"]});
        let recorded = |text| recorded_words(answers.as_object().unwrap(), text);
        let both = words_with_note("Canary, Nightly", Some("Both are free"));
        assert_eq!(both, "Canary, Nightly\n- note: Both are free");
        assert_eq!(recorded(Some(&both)).as_deref(), Some(both.as_str()));
        // An agent's answer in a log from before the note.
        assert_eq!(
            recorded(Some("Both are free")).as_deref(),
            Some(both.as_str())
        );
        for same in [None, Some(" "), Some("Canary, Nightly")] {
            assert_eq!(recorded(same).as_deref(), Some("Canary, Nightly"));
        }
        let none = serde_json::json!({"name": " "});
        assert_eq!(
            recorded_words(none.as_object().unwrap(), Some("Ask the person")).as_deref(),
            Some("Ask the person")
        );
    }
}
