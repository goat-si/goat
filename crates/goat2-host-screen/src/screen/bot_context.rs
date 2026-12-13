//! Host-side resolution for tagged bot mentions (`ComposerContextRecord::Bot` and local
//! `ComposerContextRecord::Thread` references that target a bot's conversation thread) plus
//! peer-bot sender identity addenda for inter-bot `thread.send` turns.

use std::collections::HashMap;

use goat2_contracts::{Actor, BotProfile, ComposerContextRecord, ThreadId};

const MAX_REACHABLE_BOTS_NOTICE: usize = 12;
const MAX_PURPOSE_CHARS: usize = 200;

/// Host-resolved status for one tagged bot context record (`ComposerContextRecord::Bot`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResolvedBotContext {
    /// Active (non-archived) bot on this machine.
    Active {
        bot_id: String,
        thread_id: String,
        name: String,
        purpose: Option<String>,
        /// True when the tagged bot owns the conversation receiving the message.
        is_self: bool,
    },
    /// Unknown or archived bot; formatted fail-closed with the reachable bots named.
    Unavailable {
        bot_id: String,
        name: Option<String>,
        reason: String,
    },
}

fn norm_key(raw: &str) -> String {
    raw.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .to_ascii_lowercase()
}

fn clean_purpose(raw: &str) -> Option<String> {
    let collapsed = raw.split_whitespace().collect::<Vec<_>>().join(" ");
    if collapsed.is_empty() {
        return None;
    }
    if collapsed.chars().count() <= MAX_PURPOSE_CHARS {
        return Some(collapsed);
    }
    let truncated: String = collapsed.chars().take(MAX_PURPOSE_CHARS).collect();
    Some(format!("{truncated}…"))
}

fn reachable_bots_notice(bots: &[BotProfile]) -> String {
    let mut active: Vec<&BotProfile> = bots.iter().filter(|b| b.archived_at.is_none()).collect();
    let mut counts: HashMap<String, usize> = HashMap::new();
    for b in &active {
        *counts.entry(norm_key(&b.name)).or_default() += 1;
    }
    active.sort_by(|a, b| {
        norm_key(&a.name)
            .cmp(&norm_key(&b.name))
            .then_with(|| a.bot_id.as_str().cmp(b.bot_id.as_str()))
    });
    let labels: Vec<&str> = active
        .into_iter()
        .filter(|b| counts.get(&norm_key(&b.name)) == Some(&1))
        .take(MAX_REACHABLE_BOTS_NOTICE)
        .map(|b| {
            let trimmed = b.name.trim();
            if trimmed.is_empty() {
                b.bot_id.as_str()
            } else {
                trimmed
            }
        })
        .collect();
    if labels.is_empty() {
        "Reachable bots: none.".into()
    } else {
        format!("Reachable bots: {}.", labels.join(", "))
    }
}

fn active_bot_context(bot: &BotProfile, current_thread: &ThreadId) -> ResolvedBotContext {
    let name = bot.name.trim();
    ResolvedBotContext::Active {
        bot_id: bot.bot_id.as_str().to_owned(),
        thread_id: bot.session_thread_id.as_str().to_owned(),
        name: if name.is_empty() {
            bot.bot_id.as_str().to_owned()
        } else {
            name.to_owned()
        },
        purpose: clean_purpose(&bot.purpose),
        is_self: bot.owns_chat(current_thread),
    }
}

/// Resolves `ComposerContextRecord::Bot` entries for a turn batch against live `bots`, and
/// returns a map from local bot chat thread ids to their [`ResolvedBotContext`] so local
/// `ComposerContextRecord::Thread` mentions of a bot's thread receive the same coordination hints.
pub fn resolve_bot_contexts_for_batch(
    bots: &[BotProfile],
    current_thread: &ThreadId,
    batch_records: &[&[ComposerContextRecord]],
) -> (
    Vec<HashMap<String, ResolvedBotContext>>,
    HashMap<String, ResolvedBotContext>,
) {
    let mut bots_by_thread = HashMap::new();
    for bot in bots {
        if bot.archived_at.is_some() {
            continue;
        }
        let ctx = active_bot_context(bot, current_thread);
        bots_by_thread.insert(bot.session_thread_id.as_str().to_owned(), ctx.clone());
        for tab in &bot.chat_tabs {
            if tab.closed_at.is_none() {
                bots_by_thread.insert(tab.thread_id.as_str().to_owned(), ctx.clone());
            }
        }
    }

    let mut per_input = Vec::with_capacity(batch_records.len());
    for records in batch_records {
        let mut resolved = HashMap::new();
        for record in *records {
            let ComposerContextRecord::Bot {
                mention_id,
                bot_id,
                name,
            } = record
            else {
                continue;
            };
            let target = bot_id.trim();
            let entry = match bots.iter().find(|b| b.bot_id.as_str() == target) {
                Some(bot) if bot.archived_at.is_none() => active_bot_context(bot, current_thread),
                found => {
                    let display = found
                        .map(|b| b.name.trim())
                        .filter(|n| !n.is_empty())
                        .map(str::to_owned)
                        .or_else(|| name.clone());
                    let label = display.as_deref().unwrap_or(target);
                    ResolvedBotContext::Unavailable {
                        bot_id: target.to_owned(),
                        name: display.clone(),
                        reason: format!(
                            "Bot \"{label}\" is not available. {}",
                            reachable_bots_notice(bots)
                        ),
                    }
                }
            };
            resolved.insert(mention_id.clone(), entry);
        }
        per_input.push(resolved);
    }

    (per_input, bots_by_thread)
}

fn frame_literal(raw: &str) -> String {
    let collapsed: String = raw
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .collect();
    let trimmed = collapsed.trim();
    let bounded: String = trimmed.chars().take(120).collect();
    serde_json::to_string(&bounded)
        .unwrap_or_else(|_| "\"\"".to_owned())
        .replace('<', "\\u003c")
        .replace('>', "\\u003e")
}

/// Host-stamped addendum identifying a peer bot when an agent-sent message (`thread.send`)
/// originates from a bot's conversation thread on this machine.
pub fn peer_bot_sender_addendum(
    bots: &[BotProfile],
    created_by: Option<&Actor>,
    sender_thread_id: Option<&ThreadId>,
) -> Option<String> {
    if !matches!(created_by, Some(Actor::Agent)) {
        return None;
    }
    let tid = sender_thread_id?;
    let bot = bots.iter().find(|b| b.owns_chat(tid))?;
    let name = bot.name.trim();
    let display = if name.is_empty() {
        bot.bot_id.as_str()
    } else {
        name
    };
    Some(format!(
        "[GOAT: this sender is bot {} (botId {}). Reply directly and concisely; do not send empty acknowledgements back.]",
        frame_literal(display),
        frame_literal(bot.bot_id.as_str()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{BotFace, BotId, BotRole, ModelSelection};

    fn make_bot(id: &str, name: &str, thread: &str, purpose: &str, archived: bool) -> BotProfile {
        BotProfile {
            bot_id: BotId::new(id),
            name: name.into(),
            purpose: purpose.into(),
            instructions: None,
            role: if id == "goat" {
                BotRole::Main
            } else {
                BotRole::Member
            },
            face: BotFace {
                shape: "circle".into(),
                color: "blue".into(),
                goat: id == "goat",
                image_url: None,
                image_crop: None,
            },
            default_model_selection: ModelSelection {
                instance_id: "inst".into(),
                model: "m".into(),
                options: Default::default(),
            },
            session_thread_id: ThreadId::new(thread),
            chat_tabs: Vec::new(),
            tools: None,
            capabilities: None,
            archived_at: archived.then(|| "2026-12-13T01:00:00Z".into()),
            exclude_shared_memory: false,
            trust_origin: Default::default(),
            approved_fallbacks: Vec::new(),
            runtime_mode: None,
            final_confirm: false,
        }
    }

    #[test]
    fn resolves_active_self_and_unavailable_bot_records_and_thread_index() {
        let bots = vec![
            make_bot("goat", "GOAT", "thr-goat", "Main assistant", false),
            make_bot("shuffle", "셔플", "thr-shuffle", "Summarizes docs", false),
            make_bot("old", "Old Bot", "thr-old", "Retired", true),
        ];
        let records = vec![
            ComposerContextRecord::Bot {
                mention_id: "bot_1".into(),
                bot_id: "shuffle".into(),
                name: Some("셔플".into()),
            },
            ComposerContextRecord::Bot {
                mention_id: "bot_2".into(),
                bot_id: "goat".into(),
                name: None,
            },
            ComposerContextRecord::Bot {
                mention_id: "bot_3".into(),
                bot_id: "old".into(),
                name: None,
            },
            ComposerContextRecord::Bot {
                mention_id: "bot_4".into(),
                bot_id: "ghost".into(),
                name: None,
            },
        ];
        let slices = [records.as_slice()];
        let (per_input, by_thread) =
            resolve_bot_contexts_for_batch(&bots, &ThreadId::new("thr-goat"), &slices);

        assert_eq!(per_input.len(), 1);
        assert_eq!(
            per_input[0].get("bot_1"),
            Some(&ResolvedBotContext::Active {
                bot_id: "shuffle".into(),
                thread_id: "thr-shuffle".into(),
                name: "셔플".into(),
                purpose: Some("Summarizes docs".into()),
                is_self: false,
            })
        );
        assert_eq!(
            per_input[0].get("bot_2"),
            Some(&ResolvedBotContext::Active {
                bot_id: "goat".into(),
                thread_id: "thr-goat".into(),
                name: "GOAT".into(),
                purpose: Some("Main assistant".into()),
                is_self: true,
            })
        );
        assert!(matches!(
            per_input[0].get("bot_3"),
            Some(ResolvedBotContext::Unavailable { reason, .. })
                if reason.contains("Old Bot") && reason.contains("Reachable bots: GOAT, 셔플.")
        ));
        assert!(matches!(
            per_input[0].get("bot_4"),
            Some(ResolvedBotContext::Unavailable { reason, .. })
                if reason.contains("ghost") && reason.contains("Reachable bots: GOAT, 셔플.")
        ));
        assert!(by_thread.contains_key("thr-shuffle"));
        assert!(by_thread.contains_key("thr-goat"));
        assert!(!by_thread.contains_key("thr-old"));
    }

    #[test]
    fn peer_bot_sender_addendum_names_bot_and_escapes_angle_brackets() {
        let bots = vec![make_bot(
            "shuffle",
            "셔플 <bot>",
            "thr-shuffle",
            "Helper",
            false,
        )];
        let addendum = peer_bot_sender_addendum(
            &bots,
            Some(&Actor::Agent),
            Some(&ThreadId::new("thr-shuffle")),
        )
        .expect("bot sender addendum");
        assert!(addendum.contains("shuffle"));
        assert!(!addendum.contains("<bot>"));
        assert!(addendum.contains("\\u003cbot\\u003e"));

        // Non-agent or non-bot thread gets none.
        assert!(
            peer_bot_sender_addendum(
                &bots,
                Some(&Actor::User),
                Some(&ThreadId::new("thr-shuffle"))
            )
            .is_none()
        );
        assert!(
            peer_bot_sender_addendum(
                &bots,
                Some(&Actor::Agent),
                Some(&ThreadId::new("thr-coding"))
            )
            .is_none()
        );
    }
}
