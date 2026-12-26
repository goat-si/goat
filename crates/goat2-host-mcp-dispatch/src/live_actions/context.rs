//! Live startup is a read of the bound thread, never an action or an observation job.
use super::*;
use goat2_contracts::leaf_directives::strip_leaf_directives;
use goat2_contracts::{
    Actor, AssistantMessagePhase, DeliveryOutcome, LiveV2Role as Role, LogEvent, LogLine,
    QuotedMessage, TurnItemBody,
};
use std::borrow::Cow;

// Match the active-thread limits in apps/web/src/voice/liveVoiceContext.ts.
const TURNS: usize = 8;
const TURN_CHARS: usize = 420;
const TITLE_CHARS: usize = 80;
/// Of the words a message quotes, so that its own words still fit in its turn.
const QUOTE_CHARS: usize = 160;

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

/// A person's message with the words it quotes. A command goes without them, as to every model.
fn with_quote<'a>(quote: Option<&QuotedMessage>, text: &'a str) -> Cow<'a, str> {
    match quote {
        Some(quote) if !goat2_contracts::is_slash_command(text) => Cow::Owned(format!(
            "Replying to \"{}\": {text}",
            clean(
                quote.selected_text.as_deref().unwrap_or(&quote.excerpt),
                QUOTE_CHARS
            )
        )),
        _ => Cow::Borrowed(text),
    }
}

/// Whether an engine's item repeats the person's input, which the host sends with the quoted message below it.
fn is_echo(item: &str, input: &str) -> bool {
    item.strip_prefix(input)
        .is_some_and(|rest| rest.is_empty() || rest.trim_start().starts_with("<quoted_message "))
}

/// The latest messages for the voice model. An agent's working notes (commentary) and the raw
/// directives its engine leaked are not for it, and they take no place in the history.
fn recent(lines: &[LogLine]) -> Vec<(Role, Cow<'_, str>)> {
    let mut pending = HashMap::new();
    let mut turns = Vec::new();
    // The input that is the last turn, as the person wrote it.
    let mut last_input = None;
    for line in lines {
        match &line.event {
            LogEvent::SessionCleared(_) => {
                pending.clear();
                turns.clear();
                last_input = None;
            }
            LogEvent::InputAccepted(input)
                if input.from.is_human()
                    && matches!(input.created_by, None | Some(Actor::User)) =>
            {
                pending.insert(
                    &input.input_id,
                    (input.text.as_str(), input.quoted_message.as_deref()),
                );
            }
            LogEvent::InputChanged(change) => {
                if let Some(text) = &change.text
                    && let Some(value) = pending.get_mut(&change.input_id)
                {
                    value.0 = text;
                }
            }
            LogEvent::InputDelivered(input) if input.outcome == DeliveryOutcome::Accepted => {
                if let Some((text, quote)) = pending.remove(&input.input_id) {
                    turns.push((Role::User, with_quote(quote, text)));
                    last_input = Some(text);
                }
            }
            LogEvent::ItemCompleted(item) => match &item.item.body {
                TurnItemBody::UserMessage {
                    text,
                    created_by: Actor::User,
                    ..
                } if !last_input.is_some_and(|input| is_echo(text, input)) => {
                    turns.push((Role::User, Cow::Borrowed(text.as_str())));
                    last_input = Some(text.as_str());
                }
                TurnItemBody::AssistantMessage {
                    phase,
                    text,
                    streaming: false,
                    ..
                } if *phase != Some(AssistantMessagePhase::Commentary) => {
                    turns.push((Role::Assistant, strip_leaf_directives(text, false)));
                    last_input = None;
                }
                _ => {}
            },
            _ => {}
        }
    }
    turns.retain(|(_, text)| !text.trim().is_empty());
    turns.drain(..turns.len().saturating_sub(TURNS));
    turns
}

fn context(title: &str, turns: Vec<(Role, Cow<'_, str>)>) -> Vec<LiveContextItem> {
    if turns.is_empty() {
        return Vec::new();
    }
    let mut items = vec![LiveContextItem {
        role: Role::User,
        text: format!("Active thread: {}", clean(title, TITLE_CHARS)),
    }];
    items.extend(turns.into_iter().map(|(role, text)| LiveContextItem {
        role,
        text: clean(&text, TURN_CHARS),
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
    use serde_json::json;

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
        assert_eq!(turns[0], (Role::Assistant, "answer 5".into()));
        assert_eq!(turns[7], (Role::Assistant, "answer 12".into()));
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

    fn said(
        seq: u64,
        phase: Option<goat2_contracts::AssistantMessagePhase>,
        text: &str,
    ) -> LogLine {
        use goat2_contracts::{ItemCompleted, ItemId, RunId};
        let mut item = crate::engine::fake::assistant_item(
            &ThreadId::new("test"),
            &ItemId::new(seq.to_string()),
            "turn",
            text,
        );
        if let TurnItemBody::AssistantMessage { phase: named, .. } = &mut item.body {
            *named = phase;
        }
        LogLine::new(
            seq,
            "2026-12-25T00:00:00Z",
            LogEvent::ItemCompleted(Box::new(ItemCompleted {
                item,
                run_id: RunId::new("run"),
                engine_locator: None,
                blob: None,
                full_item: None,
            })),
        )
    }

    #[test]
    fn a_message_brings_the_words_it_quotes_and_its_echo_is_not_repeated() {
        let excerpt = format!("{} sk-proj-ABCDEFGHIJKLMNOP1234", "Plan B keeps the cache.");
        let line = |seq, event: serde_json::Value| -> LogLine {
            LogLine::new(
                seq,
                "2026-12-25T00:00:00Z",
                serde_json::from_value(event.clone()).unwrap_or_else(|e| panic!("{e}: {event}")),
            )
        };
        let lines = [
            line(
                1,
                json!({ "type": "input.accepted", "inputId": "in-1", "clientRequestId": "c", "text": "Do that",
                "mode": "followup", "from": { "kind": "user" }, "quotedMessage": { "excerpt": excerpt } }),
            ),
            line(
                2,
                json!({ "type": "input.changed", "inputId": "in-1", "text": "Do this one" }),
            ),
            line(
                3,
                json!({ "type": "input.delivered", "inputId": "in-1", "runId": "r", "as": "turn", "outcome": "accepted" }),
            ),
        ];
        let turns = recent(&lines);
        assert_eq!(turns.len(), 1);
        assert_eq!(
            turns[0].1,
            "Replying to \"Plan B keeps the cache. [REDACTED]\": Do this one"
        );
        assert!(is_echo("Do this one", "Do this one"));
        assert!(is_echo(
            "Do this one\n\n<quoted_message text=\"full\">\nPlan B\n</quoted_message>",
            "Do this one"
        ));
        assert!(!is_echo("Do this one now", "Do this one"));
    }

    #[test]
    fn working_notes_and_raw_directives_never_reach_the_voice_model() {
        use goat2_contracts::AssistantMessagePhase::{Commentary, FinalAnswer};
        let leak = r#"::browser-complete{title="Checked browser availability only"}"#;
        let mut lines = vec![
            said(1, None, "Older engines name no phase."),
            said(2, Some(FinalAnswer), &format!("Done.\n{leak}\nAll pass.")),
            said(3, Some(FinalAnswer), leak),
        ];
        // More notes than the history holds: they must not push the answers out.
        lines.extend((4..20).map(|seq| said(seq, Some(Commentary), "Note to self: poll CI")));
        let texts: Vec<_> = local_context("thread", &lines, false)
            .into_iter()
            .map(|item| item.text)
            .collect();
        assert_eq!(
            texts,
            [
                "Active thread: thread",
                "Older engines name no phase.",
                "Done. All pass."
            ]
        );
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
            let items = context(&text, vec![(Role::User, text.as_str().into())]);
            for item in items {
                assert!(item.text.contains("safe"));
                assert!(!item.text.contains("ABC"));
            }
            assert!(!clean(&text, 18).contains("ABC"));
        }
        assert_eq!(clean(&"🎧".repeat(1000), TURN_CHARS).chars().count(), 420);
    }
}
