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

fn local_context(title: &str, lines: &[LogLine], has_more: bool) -> Vec<LiveContextItem> {
    // A switch can point to a sibling outside the page. Do not infer its ancestry
    // from a partial log. With no switch in the tail all its turns are linear.
    if lines
        .iter()
        .any(|line| matches!(line.event, LogEvent::BranchSwitched(_)))
    {
        if has_more {
            return Vec::new();
        }
        let active = goat2_host_ports::core::branch::active_branch_lines_at(lines, None, None);
        return context(title, recent(&active));
    }
    context(title, recent(lines))
}

impl Bridge {
    pub(super) async fn initial_context(
        &self,
        scope: &LiveScope,
    ) -> LiveResult<Vec<LiveContextItem>> {
        let card = self.with_card(scope, |_, card| Ok(card))?;
        // A synchronized peer card has no active-branch topology. Its excerpt
        // can survive a clear or a sibling switch. Never replay it as history.
        if card.machine.is_some() {
            return Ok(Vec::new());
        }
        let seq = card.applied_seq;
        let store = self.host.store().clone();
        let permit = self
            .reads
            .clone()
            .try_acquire_owned()
            .map_err(|_| Code::Overloaded)?;
        let items = tokio::task::spawn_blocking(move || -> LiveResult<_> {
            let _permit = permit;
            let (lines, has_more) = store
                .read_page(&card.id, u64::MAX, 128)
                .map_err(|_| Code::HostOffline)?;
            Ok(local_context(&card.title, &lines, has_more))
        })
        .await
        .map_err(|_| Code::HostOffline)??;
        self.with_card(scope, |_, current| {
            // A clear or branch switch during the blocking read invalidates the snapshot.
            Ok(if current.applied_seq == seq {
                items
            } else {
                Vec::new()
            })
        })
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
                        full_item: None,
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
    fn fresh_root_and_sibling_switch_never_seed_replaced_answers() {
        use goat2_contracts::{
            BranchExecutionMode, BranchSwitched, ItemCompleted, ItemId, RunId, RunStarted,
        };
        let mut lines = vec![];
        let mut push = |event| {
            lines.push(LogLine::new(
                lines.len() as u64 + 1,
                "2026-12-01T00:00:00Z",
                event,
            ))
        };
        for name in ["older", "replacement"] {
            let run_id = RunId::new(name);
            push(LogEvent::RunStarted(RunStarted {
                run_id: run_id.clone(),
                input_ids: vec![],
                generation: 1,
                engine_ref: None,
            }));
            push(LogEvent::ItemCompleted(Box::new(ItemCompleted {
                item: crate::engine::fake::assistant_item(
                    &ThreadId::new("test"),
                    &ItemId::new(name),
                    name,
                    name,
                ),
                run_id: run_id.clone(),
                engine_locator: None,
                blob: None,
                full_item: None,
            })));
            push(LogEvent::BranchSwitched(Box::new(BranchSwitched {
                active_head_run_id: None,
                previous_head_run_id: Some(run_id),
                rewound_before_run_id: None,
                execution_mode: BranchExecutionMode::FreshRoot,
                engine_ref: None,
                restored_checkpoint_turn: None,
            })));
        }
        assert!(local_context("thread", &lines, false).is_empty());
        lines.push(LogLine::new(
            7,
            "2026-12-01T00:00:00Z",
            goat2_host_ports::core::branch::build_switch_event(
                RunId::new("older"),
                None,
                BranchExecutionMode::ContextCarryover,
                None,
            ),
        ));
        let items = local_context("thread", &lines, false);
        assert_eq!(items.len(), 2);
        assert_eq!(items[1].text, "older");
        assert!(local_context("thread", &lines[1..], true).is_empty());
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
