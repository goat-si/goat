use goat2_contracts::bot::{BotProfile, BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::{ThreadId, ThreadKind};

use crate::core::Host;

pub(crate) fn install_vault_policy(host: &Host) {
    let inner = std::sync::Arc::downgrade(&host.inner);
    host.inner
        .screen
        .set_vault_policy(std::sync::Arc::new(move |id| {
            inner.upgrade().is_some_and(|inner| {
                effective_thread_capabilities(&Host { inner }, &ThreadId::new(id)).personal_vaults
            })
        }));
}

#[derive(Debug, PartialEq, Eq)]
pub struct EscalationRequest {
    pub sender_thread_id: ThreadId,
    pub recipient_thread_id: ThreadId,
    pub escalated_axes: Vec<String>,
    pub approval_digest: String,
}

#[derive(Debug, PartialEq, Eq)]
pub enum EscalationVerdict {
    Allow,
    HardBlock {
        reason: &'static str,
        message: String,
    },
    NeedsHumanApproval(EscalationRequest),
}

#[allow(clippy::too_many_arguments)]
pub fn evaluate_message_escalation(
    sender: &goat2_contracts::ThreadCard,
    recipient: &goat2_contracts::ThreadCard,
    sender_run_id: &goat2_contracts::RunId,
    message: &str,
    sender_caps: BotSessionCapabilities,
    recipient_caps: BotSessionCapabilities,
    sender_tools: Option<&goat2_contracts::BotTools>,
    recipient_tools: Option<&goat2_contracts::BotTools>,
    plan_mode: bool,
    interactive: bool,
) -> EscalationVerdict {
    if sender.kind == ThreadKind::Worker
        && plan_mode
        && sender
            .parent
            .as_ref()
            .is_none_or(|p| p.thread_id != recipient.id)
    {
        return EscalationVerdict::HardBlock {
            reason: "read_only_worker_parent_only",
            message: "A worker in Plan mode may only message its direct parent.".into(),
        };
    }
    if !interactive
        && sender_caps == BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
        && (recipient_caps.personal_memory
            || recipient_caps.history
            || recipient_caps.context_awareness
            || recipient_caps.personal_skills
            || recipient_caps.personal_vaults)
    {
        return EscalationVerdict::HardBlock {
            reason: "cross_context_capability_denied",
            message: "An isolated context cannot message a personal context.".into(),
        };
    }
    let mut axes: Vec<String> = BotSessionCapabilities::escalated_bits(sender_caps, recipient_caps)
        .into_iter()
        .map(str::to_owned)
        .collect();
    if super::routing::exceeds(&sender.engine.runtime_mode, &recipient.engine.runtime_mode) {
        axes.push("runtimeMode".into());
    }
    if goat2_contracts::BotTools::narrowed(recipient_tools, sender_tools) {
        axes.push("tools".into());
    }
    if axes.is_empty() {
        return EscalationVerdict::Allow;
    }
    if !interactive {
        return EscalationVerdict::HardBlock {
            reason: "cross_context_capability_denied",
            message: "A non-interactive context cannot escalate its capabilities.".into(),
        };
    }
    use sha2::{Digest, Sha256};
    let message_hash = Sha256::digest(message.as_bytes());
    let mut hash = Sha256::new();
    for part in [
        sender_run_id.as_str().as_bytes(),
        recipient.id.as_str().as_bytes(),
        message_hash.as_slice(),
    ] {
        hash.update((part.len() as u64).to_be_bytes());
        hash.update(part);
    }
    let approval_digest = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
    EscalationVerdict::NeedsHumanApproval(EscalationRequest {
        sender_thread_id: sender.id.clone(),
        recipient_thread_id: recipient.id.clone(),
        escalated_axes: axes,
        approval_digest,
    })
}

pub fn effective_bot_capabilities(bot: &BotProfile) -> BotSessionCapabilities {
    let ceiling = if bot.trust_origin == BotTrustOrigin::LocalOwner {
        BotSessionCapabilities::PERSONAL_CAPABILITIES
    } else {
        BotSessionCapabilities::NO_PERSONAL_CAPABILITIES
    };
    let mut effective = ceiling.intersect(bot.capabilities.unwrap_or(ceiling));
    if bot.exclude_shared_memory {
        effective.personal_memory = false;
    }
    effective
}

pub(crate) fn bot_personal_memory_access(bot: &BotProfile) -> bool {
    if bot.trust_origin == BotTrustOrigin::LocalOwner && bot.capabilities.is_none() {
        true
    } else {
        effective_bot_capabilities(bot).personal_memory
    }
}

/// Intersect the ceilings of every local ancestor. Missing or remote ancestry fails closed.
pub fn effective_thread_capabilities(host: &Host, thread_id: &ThreadId) -> BotSessionCapabilities {
    thread_capabilities(host, thread_id, false)
}

/// Legacy profiles excluded shared memory but retained their bot-local notes. Explicit
/// capability selections remove those notes when their personal-memory bit is false.
pub(crate) fn personal_memory_access(host: &Host, thread_id: &ThreadId) -> bool {
    thread_capabilities(host, thread_id, true).personal_memory
}

fn thread_capabilities(
    host: &Host,
    thread_id: &ThreadId,
    legacy_bot_memory: bool,
) -> BotSessionCapabilities {
    let mut caps = BotSessionCapabilities::PERSONAL_CAPABILITIES;
    let mut pending = vec![thread_id.clone()];
    let mut visited = std::collections::HashSet::new();
    while let Some(id) = pending.pop() {
        if !visited.insert(id.clone()) {
            continue;
        }
        if visited.len() > 1024 {
            return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        }
        let Some(card) = host.inner.store.card(&id) else {
            return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        };
        if id.as_str().starts_with("thr_slack_unlinked_") {
            return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        }
        if id.as_str().starts_with("thr_slack_") {
            let Ok(lines) = host.inner.store.read_after(&id, 0) else {
                return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
            };
            for line in lines {
                if let goat2_contracts::LogEvent::InputAccepted(input) = line.event
                    && let goat2_contracts::InputSource::Slack {
                        connection_id,
                        team_id,
                        user_id,
                        ..
                    } = input.from
                    && !crate::channels::slack_runtime::sender_is_linked(
                        host,
                        &connection_id,
                        &team_id,
                        &user_id,
                    )
                {
                    return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
                }
            }
        }
        let bot = card
            .bot_id
            .as_ref()
            .and_then(|id| host.bot(id))
            .or_else(|| super::registry::bot_of_thread(host, &id));
        if let Some(bot) = bot {
            let mut bot_caps = effective_bot_capabilities(&bot);
            if legacy_bot_memory {
                bot_caps.personal_memory = bot_personal_memory_access(&bot);
            }
            caps = caps.intersect(bot_caps);
        } else if card.bot_id.is_some() || card.kind == ThreadKind::Bot {
            return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
        }
        if let Some(parent) = card.parent {
            pending.push(parent.thread_id);
        }
        if let Some(launched) = card.launched_by {
            if launched.environment_id.is_some() {
                return BotSessionCapabilities::NO_PERSONAL_CAPABILITIES;
            }
            pending.push(ThreadId::new(launched.thread_id.as_str()));
        }
        if let Some(side) = card.side_chat_of {
            pending.push(side);
        }
        if let Some(fork) = card.forked_from {
            pending.push(fork.thread_id);
        }
    }
    caps
}

#[cfg(test)]
mod tests {
    use super::effective_bot_capabilities;
    use goat2_contracts::bot::{BotProfile, BotSessionCapabilities as Caps, BotTrustOrigin};
    use serde_json::json;

    #[test]
    fn untrusted_origins_cannot_claim_personal_capabilities() {
        let mut bot: BotProfile = serde_json::from_value(json!({
            "botId":"member", "name":"Member", "purpose":"test",
            "face":{"shape":"circle","color":"blue","goat":false},
            "role":"member", "sessionThreadId":"thread",
            "defaultModelSelection":{"instanceId":"codex","model":"gpt-5"}
        }))
        .unwrap();
        bot.capabilities = Some(Caps::PERSONAL_CAPABILITIES);
        for origin in [
            BotTrustOrigin::Organization,
            BotTrustOrigin::InstalledTemplate,
            BotTrustOrigin::Unknown,
        ] {
            bot.trust_origin = origin;
            assert_eq!(
                effective_bot_capabilities(&bot),
                Caps::NO_PERSONAL_CAPABILITIES
            );
        }
        bot.trust_origin = BotTrustOrigin::LocalOwner;
        bot.exclude_shared_memory = true;
        assert!(!effective_bot_capabilities(&bot).personal_memory);
    }
}
