//! Composition for questions whose original engine callback died with the host.

use goat2_contracts::{
    LogEvent, RequestKind, RequestOpened, RequestOutcome, RequestResolved, RequestResponseMode,
    TurnItem, TurnItemBody, UserInputQuestion,
};
use serde_json::{Map, Value};

/// Copy only source questions the engine explicitly marked as safe for message recovery.
pub(super) fn restart_questions(item: Option<&TurnItem>) -> Option<Vec<UserInputQuestion>> {
    let TurnItemBody::UserInputRequest {
        questions,
        restart_message_eligible: Some(true),
        ..
    } = &item?.body
    else {
        return None;
    };
    (!questions.is_empty() && questions.iter().all(|q| !q.question.trim().is_empty()))
        .then(|| questions.clone())
}

/// A newer question closes recovered message questions explicitly, so replay, old readers and the
/// web mirror all see the same durable request history.
pub(super) fn supersede_message_questions(open_requests: &[RequestOpened]) -> Vec<LogEvent> {
    open_requests
        .iter()
        .filter(|request| {
            request.kind == RequestKind::Question
                && request.response_mode == Some(RequestResponseMode::Message)
        })
        .map(|request| {
            LogEvent::RequestResolved(RequestResolved {
                request_id: request.request_id.clone(),
                outcome: RequestOutcome::Cancel,
                option_id: None,
                text: None,
                answers: None,
            })
        })
        .collect()
}

/// Preserve the question and its choices alongside the person's answer in the new turn.
pub(super) fn message_answer(
    questions: &[UserInputQuestion],
    answers: Option<&Map<String, Value>>,
    note: Option<&str>,
) -> Option<String> {
    if questions.is_empty() || questions.iter().any(|q| q.question.trim().is_empty()) {
        return None;
    }
    let answers = answers.cloned().unwrap_or_default();
    if answers.is_empty() && note.is_none_or(|s| s.trim().is_empty()) {
        return None;
    }
    let mut text = String::from("Answer to the question interrupted by restart:\n");
    for q in questions {
        text.push_str(&format!("\nQuestion: {}\n", q.question));
        for option in &q.options {
            text.push_str(&format!("- {}: {}\n", option.label, option.description));
        }
    }
    text.push_str("\nAnswers:");
    text.push_str(&crate::bot::asks::answers_text(questions, &answers, note));
    Some(text)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn message_keeps_question_choices_and_answer() {
        let questions = vec![UserInputQuestion {
            id: "choice".into(),
            header: "Release".into(),
            question: "Which release?".into(),
            options: vec![goat2_contracts::UserInputOption {
                label: "Hold".into(),
                description: "Wait".into(),
                value: None,
                preview: None,
            }],
            multi_select: None,
            allow_custom_answer: None,
            initial_answer: None,
            required: None,
        }];
        let answers = Map::from_iter([("choice".into(), Value::String("Hold".into()))]);
        let text = message_answer(&questions, Some(&answers), None).unwrap();
        assert!(text.contains("Which release?"));
        assert!(text.contains("Hold: Wait"));
        assert!(text.contains("Which release?: Hold"));
        assert!(message_answer(&questions, None, None).is_none());
        assert!(message_answer(&[], Some(&answers), None).is_none());
    }
}
