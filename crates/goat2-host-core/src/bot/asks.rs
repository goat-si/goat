//! An agent's own questions to the person (`goat_ask`, path `request.ask`): a decision among
//! options, or 1 to 4 questions with options shown in turn on one card (PRD part2/bot.md 3).
//!
//! The card is the same `user_input_request` item an engine question records (v1
//! `OrchestrationV2UserInputQuestion`, `channelNativeQuestionCards.ts` shape), so the UI draws
//! both one way. Lifted from GOAT v1 (goat origin/dev 916b5ccc1b2): the question/option shape
//! from `packages/contracts/src/orchestrationV2.ts`, distinct option labels and the exact-label
//! answer from `channels/channelDecisionChoices.ts` (matchingOption); the limits (1-4
//! questions, 2-4 options, header at most 12 characters) are Claude AskUserQuestion's, which v1
//! maps to the same item (`ClaudeAdapterV2.ts`).
//!
//! An agent's own request is written with `origin: agent` and `runId: null`: it is answered by
//! turning the answer into a new input (the engine never holds it), so it stays open across runs
//! and restarts.

use goat2_contracts::{
    ItemId, RequestId, RunId, ThreadId, TurnItem, TurnItemBody, TurnItemStatus, UserInputQuestion,
};
use serde_json::Value;

#[cfg(test)]
use crate::api::{AskKind, RequestAskArgs};
use crate::core::Host;

// The limits, `expiry` and `check` (the MCP router checks `goat_ask` with them before the host runs it) live in
// goat2-host-ports (PART_HOT Wave 2 W2-ports).
pub use goat2_host_ports::bot::asks::*;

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

/// The waiting item for an agent's questions.
pub fn question_item(
    thread: &ThreadId,
    run: &RunId,
    request: &RequestId,
    questions: Vec<UserInputQuestion>,
) -> TurnItem {
    let now = crate::util::now_rfc3339();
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

/// The questions of a request's waiting item, from the thread log.
pub fn questions_of(host: &Host, thread: &ThreadId, item: &ItemId) -> Vec<UserInputQuestion> {
    let Ok(lines) = host.store().read_after(thread, 0) else {
        return Vec::new();
    };
    lines
        .into_iter()
        .rev()
        .find_map(|l| match l.event {
            goat2_contracts::LogEvent::ItemCompleted(done) if &done.item.id == item => {
                match done.item.body {
                    TurnItemBody::UserInputRequest { questions, .. } => Some(questions),
                    _ => None,
                }
            }
            _ => None,
        })
        .unwrap_or_default()
}

fn answer_words(v: &Value) -> Option<String> {
    match v {
        Value::String(s) => Some(s.clone()),
        Value::Array(items) => {
            let words: Vec<String> = items.iter().filter_map(answer_words).collect();
            (!words.is_empty()).then(|| words.join(", "))
        }
        Value::Object(map) => map.get("answers").and_then(answer_words),
        _ => None,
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
    if let Some(note) = note.filter(|n| !n.trim().is_empty()) {
        lines.push(format!("\n- note: {note}"));
    }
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
    let id = super::decisions::item_id(thread, request);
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
}
