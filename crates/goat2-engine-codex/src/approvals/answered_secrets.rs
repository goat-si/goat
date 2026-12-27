//! Answers to questions Codex marked secret, taken out of everything a session reports.

use goat2_engine_api::{EngineEvent, TurnOutcome};
use serde_json::{Map, Value};

use crate::contract::{ItemId, TurnItem, TurnItemBody};

/// A single character is no secret, and hiding it would blank every text of the session.
const MIN_SECRET_CHARS: usize = 2;
const HIDDEN: &str = "[redacted]";

/// Answers a person gave to questions Codex marked secret. They go to Codex, and are taken out of
/// everything the session reports afterwards. Shared by the driver, which adds them, and the
/// session's own reads.
#[derive(Clone, Default)]
pub(crate) struct AnsweredSecrets(std::sync::Arc<std::sync::Mutex<Answered>>);

#[derive(Default)]
struct Answered {
    /// The longest first, so no part of one stays behind a shorter one.
    secrets: Vec<String>,
    held: Vec<HeldText>,
}

/// The end of an item's live text that its next piece could turn into an answer.
struct HeldText {
    turn_id: String,
    item_id: ItemId,
    /// None for the item's own text.
    stream_kind: Option<goat2_contracts::ContentStreamKind>,
    text: String,
}

impl HeldText {
    fn into_event(self) -> EngineEvent {
        let Self {
            turn_id,
            item_id,
            stream_kind,
            text,
        } = self;
        match stream_kind {
            Some(stream_kind) => EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            },
            None => EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            },
        }
    }
}

/// Members of an item that name or time it, or choose its shape. They never hold an answer, and a
/// short answer that happens to be part of one ("2026", "completed") must not change them.
fn is_structure(key: &str) -> bool {
    key == "id"
        || ["Id", "Ids", "At"].iter().any(|end| key.ends_with(end))
        || matches!(
            key,
            "type"
                | "status"
                | "kind"
                | "phase"
                | "driver"
                | "delivery"
                | "severity"
                | "origin"
                | "decision"
                | "operation"
                | "strength"
                | "requestKind"
                | "autoReview"
        )
}

impl AnsweredSecrets {
    fn lock(&self) -> std::sync::MutexGuard<'_, Answered> {
        self.0
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    pub(crate) fn all(&self) -> Vec<String> {
        self.lock().secrets.clone()
    }

    /// Remembers the answers to these questions; an empty one hides nothing.
    pub(crate) fn remember(&self, questions: &[String], answers: &Map<String, Value>) {
        let all = &mut self.lock().secrets;
        for answer in questions.iter().filter_map(|id| answers.get(id)) {
            let values = answer
                .as_array()
                .map_or(std::slice::from_ref(answer), Vec::as_slice);
            all.extend(
                values
                    .iter()
                    .map(|v| v.as_str().map_or_else(|| v.to_string(), str::to_owned))
                    .flat_map(|text| spellings(text.trim()))
                    .filter(|text| text.chars().count() >= MIN_SECRET_CHARS),
            );
        }
        all.sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        all.dedup();
    }

    /// The event without any answer, after the live text that waited and that it ends. The end of
    /// a live text waits here while its next piece could turn it into an answer.
    pub(crate) fn hide(&self, event: EngineEvent) -> Vec<EngineEvent> {
        let mut state = self.lock();
        let Answered { secrets, held } = &mut *state;
        if secrets.is_empty() {
            return vec![event];
        }
        let live = match event {
            EngineEvent::TextDelta {
                turn_id,
                item_id,
                text,
            } => HeldText {
                turn_id,
                item_id,
                stream_kind: None,
                text,
            },
            EngineEvent::ContentDelta {
                turn_id,
                item_id,
                stream_kind,
                text,
            } => HeldText {
                turn_id,
                item_id,
                stream_kind: Some(stream_kind),
                text,
            },
            event => {
                let mut events: Vec<_> = held
                    .extract_if(.., |held| match &event {
                        EngineEvent::ItemCompleted { item, .. } => held.item_id == item.id,
                        EngineEvent::TurnFinished { turn_id, .. } => held.turn_id == *turn_id,
                        EngineEvent::Exited { .. } => true,
                        _ => false,
                    })
                    .map(|mut held| {
                        // The text ends here: a shorter answer that waited for a longer one.
                        hide_text(secrets, &mut held.text);
                        held.into_event()
                    })
                    .collect();
                events.push(hide_in_event(secrets, event));
                return events;
            }
        };
        let waiting = held.iter().position(|held| {
            held.turn_id == live.turn_id
                && held.item_id == live.item_id
                && held.stream_kind == live.stream_kind
        });
        let mut text = waiting.map_or_else(String::new, |at| held.remove(at).text);
        text.push_str(&live.text);
        let (shown, from) = without_secrets(secrets, &text, true);
        if from < text.len() {
            held.push(HeldText {
                turn_id: live.turn_id.clone(),
                item_id: live.item_id.clone(),
                stream_kind: live.stream_kind,
                text: text.split_off(from),
            });
        }
        if shown.is_empty() {
            return Vec::new();
        }
        vec![
            HeldText {
                text: shown,
                ..live
            }
            .into_event(),
        ]
    }

    /// A record read from Codex without any answer.
    pub(crate) fn hide_in_value(&self, value: &mut Value) {
        hide_value(&self.all(), value, Shape::Record);
    }

    /// A text that leaves the session outside an event without any answer.
    pub(crate) fn hide_in_text(&self, mut text: String) -> String {
        hide_text(&self.all(), &mut text);
        text
    }

    /// An item read back from Codex without any answer.
    pub(crate) fn hide_in_item(&self, mut item: TurnItem) -> TurnItem {
        let secrets = self.all();
        if !secrets.is_empty() {
            hide_item(&secrets, &mut item);
        }
        item
    }
}

fn hide_in_event(secrets: &[String], mut event: EngineEvent) -> EngineEvent {
    match &mut event {
        EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. } => {
            hide_item(secrets, item);
            // What replaces an answer can be longer: the stored output keeps its bound.
            if let TurnItemBody::DynamicTool {
                output,
                output_omitted,
                ..
            } = &mut item.body
                && output.is_some()
            {
                *output = crate::items::kept_json(output.take());
                if output.is_none() {
                    *output_omitted = Some(true);
                }
            }
        }
        EngineEvent::RequestOpened { summary, item, .. }
        | EngineEvent::SessionRequestOpened { summary, item, .. } => {
            hide_text(secrets, summary);
            if let Some(item) = item {
                hide_item(secrets, item);
            }
        }
        EngineEvent::SubagentUpdate {
            title, progress, ..
        } => {
            for text in [title, progress].into_iter().flatten() {
                hide_text(secrets, text);
            }
        }
        EngineEvent::TurnFinished {
            outcome: TurnOutcome::Failed { reason },
            ..
        }
        | EngineEvent::Exited { reason } => hide_text(secrets, reason),
        EngineEvent::PromptSuggestion { text, .. } => hide_text(secrets, text),
        EngineEvent::AuthRequired { message, .. } | EngineEvent::UsageLimited { message, .. } => {
            hide_text(secrets, message)
        }
        EngineEvent::ProviderRetry { failure, .. } => hide_text(secrets, &mut failure.message),
        EngineEvent::GoalUpdated { goal: Some(goal) } => {
            hide_text(secrets, &mut goal.objective);
        }
        _ => {}
    }
    event
}

/// `text` without its answers, and how far it was read: with `more` to come, up to the first
/// place from which the rest could still become an answer or a longer one.
fn without_secrets(secrets: &[String], text: &str, more: bool) -> (String, usize) {
    let mut out = String::with_capacity(text.len());
    let mut at = 0;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        if more
            && secrets
                .iter()
                .any(|s| s.len() > rest.len() && s.starts_with(rest))
        {
            break;
        }
        if let Some(secret) = secrets.iter().find(|s| rest.starts_with(s.as_str())) {
            out.push_str(HIDDEN);
            at += secret.len();
        } else {
            out.push(c);
            at += c.len_utf8();
        }
    }
    (out, at)
}

/// An answer as it can be repeated: whole, as JSON text writes it, and line by line, since a
/// summary keeps one line.
fn spellings(answer: &str) -> Vec<String> {
    let mut all = vec![answer.to_owned()];
    let escaped = Value::from(answer).to_string();
    all.push(escaped[1..escaped.len() - 1].to_owned());
    all.extend(answer.lines().map(|line| line.trim().to_owned()));
    all
}

/// Where the start of an answer begins that a cut ("…") left at the end of `text`; a single
/// character of one says nothing.
fn cut_answer(secrets: &[String], text: &str) -> Option<usize> {
    let kept = text.strip_suffix('…')?;
    kept.char_indices().map(|(at, _)| at).find(|&at| {
        let end = &kept[at..];
        end.chars().nth(1).is_some() && secrets.iter().any(|s| s.starts_with(end))
    })
}

fn hide_text(secrets: &[String], text: &mut String) {
    if secrets.iter().any(|s| text.contains(s.as_str())) {
        *text = without_secrets(secrets, text, false).0;
    }
    if let Some(at) = cut_answer(secrets, text) {
        text.truncate(at);
        text.push_str(HIDDEN);
        text.push('…');
    }
}

/// How much of a value's own shape is known.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Shape {
    /// An item: its members and their types are fixed.
    Item,
    /// A record of Codex: known members name and place it.
    Record,
    /// What a tool took and gave back: anything can be an answer.
    Free,
}

fn hide_value(secrets: &[String], value: &mut Value, shape: Shape) {
    match value {
        Value::String(text) => hide_text(secrets, text),
        Value::Number(_) | Value::Bool(_) if shape != Shape::Item => {
            let shown = value.to_string();
            let mut text = shown.clone();
            hide_text(secrets, &mut text);
            if text != shown {
                *value = Value::String(text);
            }
        }
        Value::Array(values) => {
            for value in values {
                hide_value(secrets, value, shape);
            }
        }
        Value::Object(members) => {
            for (mut key, mut value) in std::mem::take(members) {
                let known = shape != Shape::Free
                    && (is_structure(&key) || (shape == Shape::Record && key.ends_with("Index")));
                if !known || value.is_object() || value.is_array() {
                    let within = if matches!(key.as_str(), "input" | "output") {
                        Shape::Free
                    } else {
                        shape
                    };
                    hide_value(secrets, &mut value, within);
                }
                if shape != Shape::Item && !known {
                    hide_text(secrets, &mut key);
                }
                members.insert(key, value);
            }
        }
        _ => {}
    }
}

fn hide_item(secrets: &[String], item: &mut TurnItem) {
    // Copied out of the output, numbers included: kept only when none of it is an answer.
    if let TurnItemBody::DynamicTool { output_meta, .. } = &mut item.body {
        let shown = serde_json::to_value(&*output_meta).unwrap_or_default();
        let mut hidden = shown.clone();
        hide_value(secrets, &mut hidden, Shape::Free);
        if hidden != shown {
            *output_meta = None;
        }
    }
    let mut json = serde_json::to_value(&*item).unwrap_or_default();
    hide_value(secrets, &mut json, Shape::Item);
    match serde_json::from_value(json) {
        Ok(hidden) => *item = hidden,
        // Never the text itself: an item whose shape the answer is part of is not shown.
        Err(_) => {
            item.title = None;
            item.body = TurnItemBody::SystemNotice {
                message: "GOAT hid this item because it repeats a secret answer.".into(),
                severity: Some(goat2_contracts::NoticeSeverity::Warning),
            };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn command(input: &str, output: &str) -> TurnItem {
        serde_json::from_value(json!({
            "id": "exec-1234", "threadId": "t", "runId": null, "providerThreadId": null,
            "providerTurnId": "turn-1234", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 1, "status": "completed", "title": "Ran it",
            "startedAt": "2026-12-26T00:00:00.123Z", "completedAt": "2026-12-26T00:00:00.123Z",
            "updatedAt": "2026-12-26T00:00:00.123Z", "type": "command_execution",
            "input": input, "output": output, "exitCode": 0
        }))
        .unwrap()
    }

    /// Short answers and ones that are words of the item's own format are hidden in its text only.
    #[test]
    fn an_answer_is_hidden_in_text_and_never_in_what_identifies_an_item() {
        for secret in ["hunter2", "1234", "2026", "completed", "command_execution"] {
            let answers = json!({"pw": secret, "other": "visible-value"});
            let known = AnsweredSecrets::default();
            known.remember(&["pw".into()], answers.as_object().unwrap());
            let item = command(
                &format!("login {secret}"),
                &format!("used {secret} visible-value"),
            );
            let hidden = known.hide_in_item(item.clone());
            let mut wanted = item;
            let TurnItemBody::CommandExecution { input, output, .. } = &mut wanted.body else {
                unreachable!()
            };
            *input = "login [redacted]".into();
            *output = Some("used [redacted] visible-value".into());
            assert_eq!(hidden, wanted, "{secret}");
        }
    }

    fn answered(values: Value) -> AnsweredSecrets {
        let known = AnsweredSecrets::default();
        known.remember(&["pw".into()], json!({ "pw": values }).as_object().unwrap());
        known
    }

    #[test]
    fn a_short_answer_is_hidden_inside_words_and_an_empty_one_hides_nothing() {
        let hidden = answered(json!(["42", " "])).hide_in_item(command("use pin42", "42"));
        let TurnItemBody::CommandExecution { input, output, .. } = hidden.body else {
            unreachable!()
        };
        assert_eq!(input, "use pin[redacted]");
        assert_eq!(output.as_deref(), Some("[redacted]"));
    }

    fn delta(item: &str, text: &str) -> EngineEvent {
        EngineEvent::TextDelta {
            turn_id: "t".into(),
            item_id: ItemId::new(item),
            text: text.into(),
        }
    }

    fn text_of(events: &[EngineEvent], item: &str) -> String {
        events
            .iter()
            .filter_map(|e| match e {
                EngineEvent::TextDelta { item_id, text, .. } if item_id.as_str() == item => {
                    Some(text.as_str())
                }
                _ => None,
            })
            .collect()
    }

    /// However the text is cut, and with texts of two items mixed, no answer gets through and
    /// everything else does.
    #[test]
    fn an_answer_split_over_live_text_is_hidden() {
        let known = answered(json!(["abc", "abcdef", "aba", "비밀번호"]));
        for (text, wanted) in [
            ("x abcdef y", "x [redacted] y"),
            ("x abcde", "x [redacted]de"),
            ("xaba", "x[redacted]"),
            ("ab abab", "ab [redacted]b"),
            ("새 비밀번호 비밀", "새 [redacted] 비밀"),
        ] {
            let mut events = Vec::new();
            for c in text.chars() {
                events.extend(known.hide(delta("a", &c.to_string())));
                events.extend(known.hide(delta("b", "ab ")));
            }
            events.extend(known.hide(EngineEvent::TurnFinished {
                turn_id: "t".into(),
                outcome: TurnOutcome::Done,
            }));
            assert_eq!(text_of(&events, "a"), wanted, "{text}");
            assert_eq!(text_of(&events, "b"), "ab ".repeat(text.chars().count()));
            assert!(matches!(
                events.last(),
                Some(EngineEvent::TurnFinished { .. })
            ));
        }
    }

    /// What a tool took and gave back can hold the answer as a number or as a name.
    #[test]
    fn an_answer_is_hidden_in_numbers_and_names_of_free_values() {
        let item: TurnItem = serde_json::from_value(json!({
            "id": "tool-42", "threadId": "t", "runId": null, "providerThreadId": null,
            "providerTurnId": "turn-42", "nativeItemRef": null, "parentItemId": null,
            "ordinal": 42, "status": "completed", "title": null,
            "startedAt": null, "completedAt": null, "updatedAt": "2026-12-26T00:00:42.000Z",
            "type": "dynamic_tool", "toolName": "login",
            "input": {"pin": 42, "42": "x", "n": [142, 7]}, "output": {"used": {"42": 42.5}}
        }))
        .unwrap();
        let hidden = answered(json!("42")).hide_in_item(item.clone());
        let mut wanted = item;
        let TurnItemBody::DynamicTool { input, output, .. } = &mut wanted.body else {
            unreachable!()
        };
        *input = json!({"pin": "[redacted]", "[redacted]": "x", "n": ["1[redacted]", 7]});
        *output = Some(json!({"used": {"[redacted]": "[redacted].5"}}));
        assert_eq!(hidden, wanted);
    }

    #[test]
    fn a_metadata_record_keeps_its_ids_and_loses_the_answer() {
        let mut record = json!({
            "turnId": "turn-42", "contentIndex": 42, "pin": 42, "42": "x",
            "input": {"text": "pin42"}
        });
        answered(json!("42")).hide_in_value(&mut record);
        assert_eq!(
            record,
            json!({
                "turnId": "turn-42", "contentIndex": 42, "pin": "[redacted]", "[redacted]": "x",
                "input": {"text": "pin[redacted]"}
            })
        );
    }

    /// A command is cut before it reaches the filter: the start of an answer at the cut is hidden.
    #[test]
    fn an_answer_cut_off_by_a_summary_is_hidden() {
        let known = answered(json!(["abcdef", "first line\nsecond \"line\""]));
        let long = format!("{} abcdef tail", "x".repeat(193));
        let mut started = command(&crate::items::summary_line(&long), "");
        assert!(
            matches!(&started.body, TurnItemBody::CommandExecution { input, .. }
            if input.ends_with(" abcde…"))
        );
        started.title = Some("use first line…".into());
        for event in [
            EngineEvent::ItemStarted {
                turn_id: "t".into(),
                item: Box::new(started.clone()),
            },
            EngineEvent::ItemCompleted {
                turn_id: "t".into(),
                item: Box::new(started.clone()),
                locator: None,
            },
        ] {
            let events = known.hide(event);
            let [EngineEvent::ItemStarted { item, .. } | EngineEvent::ItemCompleted { item, .. }] =
                events.as_slice()
            else {
                unreachable!()
            };
            let TurnItemBody::CommandExecution { input, .. } = &item.body else {
                unreachable!()
            };
            assert!(input.ends_with("x [redacted]…"), "{input}");
            assert_eq!(item.title.as_deref(), Some("use [redacted]…"));
        }
        // As a JSON text repeats it, and an ordinary cut stays.
        let mut text = r#"{"note":"first line\nsecond \"line\""} and more…"#.to_owned();
        hide_text(&known.all(), &mut text);
        assert_eq!(text, r#"{"note":"[redacted]"} and more…"#);
    }

    /// The compact metadata copies numbers and ids out of the output.
    #[test]
    fn compact_metadata_that_repeats_an_answer_is_dropped() {
        for (count, kept) in [(42, false), (7, true)] {
            let item: TurnItem = serde_json::from_value(json!({
                "id": "tool-1", "threadId": "t", "runId": null, "providerThreadId": null,
                "providerTurnId": "turn-1", "nativeItemRef": null, "parentItemId": null,
                "ordinal": 1, "status": "completed", "title": null,
                "startedAt": null, "completedAt": null, "updatedAt": "2026-12-26T00:00:00.000Z",
                "type": "dynamic_tool", "toolName": "link", "input": {},
                "outputMeta": {"linkedCount": count}
            }))
            .unwrap();
            let hidden = answered(json!("42")).hide_in_item(item);
            let TurnItemBody::DynamicTool { output_meta, .. } = &hidden.body else {
                unreachable!()
            };
            assert_eq!(output_meta.is_some(), kept, "{count}");
        }
    }
}
