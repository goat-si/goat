//! Live startup is a read of the bound thread, never an action or an observation job.
use super::*;
use goat2_contracts::{
    Actor, DeliveryOutcome, LiveV2Role as Role, LogEvent, LogLine, TurnItemBody,
};

// Match the active-thread limits in apps/web/src/voice/liveVoiceContext.ts.
const TURNS: usize = 8;
const TURN_CHARS: usize = 420;
const TITLE_CHARS: usize = 80;

fn clean(text: &str, limit: usize) -> String {
    // Redact before truncation so a credential crossing the limit cannot leave a prefix.
    let safe = goat2_secret_redaction::redact_diagnostic(text);
    let flat = safe.split_whitespace().collect::<Vec<_>>().join(" ");
    let redacted = goat2_secret_redaction::redact_diagnostic(&flat);
    // The shared rules require a longer Google key than Live v1 does.
    let mut clean = String::new();
    for word in redacted.split_whitespace() {
        if !clean.is_empty() {
            clean.push(' ');
        }
        let secret = word.match_indices("AIza").any(|(i, _)| {
            word[i + 4..]
                .bytes()
                .take_while(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_'))
                .take(30)
                .count()
                == 30
        });
        clean.push_str(if secret { "[REDACTED]" } else { word });
    }
    clean
        .replace(
            "<UNTRUSTED_WORKSPACE_CONTEXT>",
            "[UNTRUSTED_WORKSPACE_CONTEXT]",
        )
        .replace(
            "</UNTRUSTED_WORKSPACE_CONTEXT>",
            "[/UNTRUSTED_WORKSPACE_CONTEXT]",
        )
        .chars()
        .take(limit)
        .collect()
}

fn recent(lines: &[LogLine]) -> Vec<(Role, &str)> {
    let mut pending = HashMap::new();
    let mut turns = Vec::new();
    for line in lines {
        match &line.event {
            LogEvent::SessionCleared(_) => {
                pending.clear();
                turns.clear();
            }
            LogEvent::InputAccepted(input)
                if input.from.is_human()
                    && matches!(input.created_by, None | Some(Actor::User)) =>
            {
                pending.insert(&input.input_id, input.text.as_str());
            }
            LogEvent::InputChanged(change) => {
                if let Some(text) = &change.text
                    && let Some(value) = pending.get_mut(&change.input_id)
                {
                    *value = text;
                }
            }
            LogEvent::InputDelivered(input) if input.outcome == DeliveryOutcome::Accepted => {
                if let Some(text) = pending.remove(&input.input_id) {
                    turns.push((Role::User, text));
                }
            }
            LogEvent::ItemCompleted(item) => match &item.item.body {
                TurnItemBody::UserMessage {
                    text,
                    created_by: Actor::User,
                    ..
                } if turns.last() != Some(&(Role::User, text.as_str())) => {
                    turns.push((Role::User, text.as_str()));
                }
                TurnItemBody::AssistantMessage {
                    text,
                    streaming: false,
                    ..
                } => turns.push((Role::Assistant, text.as_str())),
                _ => {}
            },
            _ => {}
        }
    }
    turns.retain(|(_, text)| !text.trim().is_empty());
    turns.drain(..turns.len().saturating_sub(TURNS));
    turns
}

fn context(title: &str, turns: Vec<(Role, &str)>) -> Vec<LiveContextItem> {
    if turns.is_empty() {
        return Vec::new();
    }
    let mut items = vec![LiveContextItem {
        role: Role::User,
        text: format!("Active thread: {}", clean(title, TITLE_CHARS)),
    }];
    items.extend(turns.into_iter().map(|(role, text)| LiveContextItem {
        role,
        text: clean(text, TURN_CHARS),
    }));
    items
}

impl Bridge {
    pub(super) async fn initial_context(
        &self,
        scope: &LiveScope,
    ) -> LiveResult<Vec<LiveContextItem>> {
        let card = self.with_card(scope, |_, card| Ok(card))?;
        let store = self.host.store().clone();
        let permit = self
            .reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Code::Overloaded)?;
        let items = tokio::task::spawn_blocking(move || -> LiveResult<_> {
            let _permit = permit;
            if card.machine.is_some() {
                // Peer authorization covers the synchronized card only.
                let answer = card.latest_answer_excerpt.trim();
                return Ok(if answer.is_empty() {
                    Vec::new()
                } else {
                    context(&card.title, vec![(Role::Assistant, answer)])
                });
            }
            let (lines, _) = store
                .read_page(&card.id, u64::MAX, 128)
                .map_err(|_| Code::HostOffline)?;
            Ok(context(&card.title, recent(&lines)))
        })
        .await
        .map_err(|_| Code::HostOffline)??;
        self.with_call(scope, |_| Ok(items))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_latest_eight_turns_survive_in_chronological_order() {
        use goat2_contracts::{ItemCompleted, ItemId, RunId};
        let lines: Vec<_> = (1..=12)
            .map(|seq| {
                let item = crate::engine::fake::assistant_item(
                    &ThreadId::new("test"),
                    &ItemId::new(seq.to_string()),
                    "turn",
                    &format!("answer {seq}"),
                );
                LogLine::new(
                    seq,
                    "2026-12-01T00:00:00Z",
                    LogEvent::ItemCompleted(Box::new(ItemCompleted {
                        item,
                        run_id: RunId::new("run"),
                        engine_locator: None,
                        blob: None,
                    })),
                )
            })
            .collect();
        let turns = recent(&lines);
        assert_eq!(turns.len(), 8);
        assert_eq!(turns[0], (Role::Assistant, "answer 5"));
        assert_eq!(turns[7], (Role::Assistant, "answer 12"));
    }

    #[test]
    fn secrets_are_removed_from_titles_and_turns_before_truncation() {
        for token in [
            "sk-proj-ABCDEFGHIJKLMNOP1234",
            "ghp_ABCDEFGHIJKLMNOP1234",
            "xoxb-ABCDEFGHIJKLMNOP",
            "Bearer   ABCDEFGHIJKLMNOP",
            "AIzaABCDEFGHIJKLMNOPQRSTUVWXYZ1234",
        ] {
            let text = format!("safe {token}");
            let items = context(&text, vec![(Role::User, &text)]);
            for item in items {
                assert!(item.text.contains("safe"));
                assert!(!item.text.contains("ABC"));
            }
            assert!(!clean(&text, 18).contains("ABC"));
        }
        assert_eq!(clean(&"🎧".repeat(1000), TURN_CHARS).chars().count(), 420);
    }
}
