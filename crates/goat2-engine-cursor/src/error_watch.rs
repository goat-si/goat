//! Failures cursor-agent reports only as reply text.
//!
//! When a run fails, `cursor-agent acp` sends one more `agent_message_chunk` that holds a blank line and
//! the failure, and still answers `session/prompt` with `stopReason: "end_turn"` (`src/acp/agent-session.ts`
//! `processPrompt`, checked on 2026.12.23). The turn would end as done although nothing was done. The
//! CLI sends the failure whole, in a chunk of its own after a blank line, while a model's reply streams in
//! pieces: only a last chunk that is exactly that counts, so a reply that quotes one stays a reply.
use goat2_engine_acp::{AgentEnv, PromptOutcomeCheck};
use serde_json::Value;
use std::collections::HashMap;
use std::sync::{Arc, Mutex, PoisonError};

/// The CLI's own messages for a failure the person has to act on.
const ACTIONS: [&str; 4] = [
    "Please sign in to continue",
    "Upgrade your plan to continue",
    "Add a payment method to continue",
    "Check your settings to continue",
];

/// What the watched prompt of one session has said so far.
#[derive(Debug, Default)]
struct Tail {
    failure: Option<String>,
}

type SharedTail = Arc<Mutex<Tail>>;

/// The running prompts of a session's process, by session id. A subagent's session is never
/// watched, so its text cannot fail the parent's turn.
#[derive(Debug, Default)]
pub struct ErrorWatch(Mutex<HashMap<String, SharedTail>>);

/// The failure a chunk states: one of [ACTIONS], or `Error: ` followed by a JavaScript error's
/// `<Name>Error: <message>` or by the CLI's `[unauthenticated]` message.
fn failure_of(chunk: &str) -> Option<String> {
    let text = chunk.strip_prefix("\n\n")?.trim();
    if ACTIONS.contains(&text) {
        return Some(text.to_owned());
    }
    let error = text.strip_prefix("Error: ")?;
    let named = error.split_once(": ").is_some_and(|(name, _)| {
        name.ends_with("Error") && name.bytes().all(|b| b.is_ascii_alphanumeric())
    });
    (named || error.starts_with("[unauthenticated]")).then(|| error.to_owned())
}

impl ErrorWatch {
    /// Follow one `session/update` of a watched session.
    pub fn observe(&self, params: &Value) {
        let tails = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        let Some(tail) = params["sessionId"].as_str().and_then(|id| tails.get(id)) else {
            return;
        };
        let mut tail = tail.lock().unwrap_or_else(PoisonError::into_inner);
        let update = &params["update"];
        match update["sessionUpdate"].as_str() {
            Some("agent_message_chunk") => {
                let text = update["content"]["text"].as_str().unwrap_or_default();
                if !text.is_empty() {
                    tail.failure = failure_of(text);
                }
            }
            // The agent went on after it: the failure did not end the prompt.
            Some("agent_thought_chunk" | "tool_call") => tail.failure = None,
            _ => {}
        }
    }

    /// Watch the prompt about to be sent on `session`. A prompt sent while another one runs gets
    /// its own record, and the earlier one's answer does not touch it.
    pub fn start(&self, session: &str, env: &AgentEnv) -> Box<dyn PromptOutcomeCheck> {
        let tail = SharedTail::default();
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert(session.to_owned(), Arc::clone(&tail));
        let secrets = env
            .set
            .iter()
            .filter(|(name, value)| {
                value.len() >= 8 && goat2_secret_redaction::is_secret_name(name)
            })
            .map(|(_, value)| value.clone())
            .chain(
                ["CURSOR_API_KEY", "CURSOR_AUTH_TOKEN"]
                    .iter()
                    .filter_map(|name| env.get(name))
                    .filter(|value| value.len() >= 8),
            )
            .collect();
        Box::new(Check { tail, secrets })
    }
}

struct Check {
    tail: SharedTail,
    secrets: Vec<String>,
}

impl PromptOutcomeCheck for Check {
    fn check(self: Box<Self>, response: &Value) -> Option<String> {
        if response["stopReason"].as_str().unwrap_or("end_turn") != "end_turn" {
            return None;
        }
        let tail = self.tail.lock().unwrap_or_else(PoisonError::into_inner);
        tail.failure
            .as_deref()
            .map(|text| goat2_engine_acp::stderr::sanitize_error_text(text, &self.secrets))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn outcome(updates: &[Value], stop: &str) -> Option<String> {
        let watch = ErrorWatch::default();
        let env = AgentEnv {
            set: vec![("CURSOR_API_KEY".into(), "opaque-value-1".into())],
            ..Default::default()
        };
        let check = watch.start("s", &env);
        for update in updates {
            watch.observe(&json!({"sessionId":"s","update":update}));
        }
        check.check(&json!({"stopReason":stop}))
    }

    fn chunk(text: &str) -> Value {
        json!({"sessionUpdate":"agent_message_chunk","content":{"type":"text","text":text}})
    }

    #[test]
    fn only_a_whole_last_chunk_is_a_failure() {
        let failure = chunk("\n\nUpgrade your plan to continue");
        let expected = Some("Upgrade your plan to continue".to_owned());
        assert_eq!(
            outcome(std::slice::from_ref(&failure), "end_turn"),
            expected
        );
        let usage = json!({"sessionUpdate":"usage_update","used":1,"size":2});
        assert_eq!(
            outcome(&[chunk("Hi"), failure.clone(), usage], "end_turn"),
            expected
        );
        assert_eq!(outcome(std::slice::from_ref(&failure), "cancelled"), None);
        for after in [
            chunk("more"),
            json!({"sessionUpdate":"tool_call","toolCallId":"t"}),
        ] {
            assert_eq!(outcome(&[failure.clone(), after], "end_turn"), None);
        }
        for text in [
            "Upgrade your plan to continue.",
            "Upgrade your plan to continue",
            "\n\nError: exit status 1",
            "\n\nError: see: below",
        ] {
            assert_eq!(outcome(&[chunk("Hi"), chunk(text)], "end_turn"), None);
        }
        // A whole reply in the same words, as a person can ask for one.
        for text in ["Please sign in to continue", "Error: TypeError: x is null"] {
            assert_eq!(outcome(&[chunk(text)], "end_turn"), None, "{text}");
        }
    }

    #[test]
    fn a_named_error_is_reported_without_the_sessions_key() {
        let reason = outcome(
            &[chunk(
                "\n\nError: RetriableError: key opaque-value-1 failed",
            )],
            "end_turn",
        )
        .unwrap();
        assert!(reason.starts_with("RetriableError: key"), "{reason}");
        assert!(!reason.contains("opaque-value-1"), "{reason}");
    }

    #[test]
    fn a_subagents_text_is_not_the_parents() {
        let watch = ErrorWatch::default();
        let check = watch.start("root", &AgentEnv::default());
        watch.observe(
            &json!({"sessionId":"child","update":chunk("\n\nPlease sign in to continue")}),
        );
        assert_eq!(check.check(&json!({"stopReason":"end_turn"})), None);
    }
}
