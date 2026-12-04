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
