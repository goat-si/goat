//! Composition for questions whose original engine callback died with the host.

use goat2_contracts::{
    LogEvent, RequestKind, RequestOpened, RequestOutcome, RequestResolved, RequestResponseMode,
    TurnItem, TurnItemBody, UserInputQuestion,
};
use serde_json::{Map, Value};

/// Copy only source questions the engine explicitly marked as safe for message recovery.
pub fn restart_questions(item: Option<&TurnItem>) -> Option<Vec<UserInputQuestion>> {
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
pub fn supersede_message_questions(open_requests: &[RequestOpened]) -> Vec<LogEvent> {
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
pub fn message_answer(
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

/// What a parent is told about a child whose result it never recorded.
#[derive(Debug, PartialEq, Eq)]
pub struct LostChildResult {
    pub run_id: Option<goat2_contracts::RunId>,
    pub status: goat2_contracts::ChildResultStatus,
    pub summary: String,
}

/// The child's own report when it made one, else how its last run ended. settled_now: a restart
/// just settled the run it had.
pub fn lost_child_result(
    child: &goat2_contracts::ThreadCard,
    fold: &goat2_contracts::Fold,
    registration: Option<&goat2_contracts::ChildRegistration>,
    settled_now: bool,
) -> LostChildResult {
    use goat2_contracts::{ChildResultStatus as Status, RunOutcome, ThreadReportOutcome as Report};
    let never_started = match registration.and_then(|r| r.accepted_inputs_before) {
        Some(before) => fold.counters.inputs == before,
        None => fold.counters.inputs == 0 && fold.counters.runs == 0,
    };
    let (status, summary) = if let Some(report) = &fold.report {
        let text = &report.summary;
        match &report.outcome {
            Report::Succeeded => (Status::Completed, text.clone()),
            Report::Failed => (Status::Failed, text.clone()),
            Report::Blocked => (Status::Failed, format!("blocked: {text}")),
            Report::Cancelled => (Status::Interrupted, format!("cancelled: {text}")),
            Report::Unknown(_) => (Status::KnownUnknown, text.clone()),
        }
    } else if never_started {
        (
            Status::NotStarted,
            "Child did not start: no input was accepted.".to_owned(),
        )
    } else {
        let status = match fold.last_run_outcome {
            _ if settled_now => Status::InterruptedByRestart,
            Some(RunOutcome::Completed) => Status::Completed,
            Some(RunOutcome::Failed) => Status::Failed,
            Some(RunOutcome::Interrupted) => Status::Interrupted,
            _ => Status::KnownUnknown,
        };
        let last_text = &child.latest_answer_excerpt;
        let summary = if settled_now {
            goat2_host_kit::harness::restart_note::cut_off_summary(last_text)
        } else {
            last_text.clone()
        };
        (status, summary)
    };
    LostChildResult {
        run_id: fold.report.as_ref().map(|report| report.run_id.clone()),
        status,
        summary: goat2_contracts::text::clamp_bytes(
            &summary,
            goat2_contracts::limits::CHILD_SUMMARY_MAX_BYTES,
        ),
    }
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
