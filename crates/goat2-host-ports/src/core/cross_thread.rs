//! Pure cross-thread escalation, bot-capability, and owner-interactive remote-launch helpers.
//!
//! Host-free logic shared by `goat2-host-core` and `goat2-host-mcp-dispatch` (PART_HOT Layer 4).

use std::collections::HashMap;

use goat2_contracts::bot::{BotProfile, BotSessionCapabilities, BotTrustOrigin};
use goat2_contracts::{
    Actor, BotConnectorBindings, BotTools, CreationSource, InputAccepted, InputId, InputSource,
    LogEvent, LogLine, RunId, RuntimeMode, ThreadCard, ThreadId, ThreadKind,
};
use sha2::{Digest, Sha256};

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

/// v1 runtimeModeRank (`orchestration-v2/DispatchModeLimit.ts`). A mode this host does not know has no rank.
pub fn runtime_mode_rank_known(mode: &RuntimeMode) -> Option<u8> {
    match mode {
        RuntimeMode::ApprovalRequired => Some(0),
        RuntimeMode::AutoAcceptEdits => Some(1),
        RuntimeMode::Auto => Some(2),
        RuntimeMode::FullAccess => Some(3),
        RuntimeMode::Unknown(_) => None,
    }
}

/// v1 exceededDispatchModeLimit (runtime mode; GOAT 2 threads have no interaction mode yet). Fails closed: an unknown
/// mode on either side counts as exceeding, so it never lets an agent answer for the person.
pub fn runtime_mode_exceeds(limit: &RuntimeMode, mode: &RuntimeMode) -> bool {
    match (
        runtime_mode_rank_known(limit),
        runtime_mode_rank_known(mode),
    ) {
        (Some(limit), Some(mode)) => mode > limit,
        _ => true,
    }
}

#[allow(clippy::too_many_arguments)] // reason: one pure verdict over both cards, both capability sets and both owning bots
pub fn evaluate_message_escalation(
    sender: &ThreadCard,
    recipient: &ThreadCard,
    sender_run_id: &RunId,
    message: &str,
    sender_caps: BotSessionCapabilities,
    recipient_caps: BotSessionCapabilities,
    sender_bot: Option<&BotProfile>,
    recipient_bot: Option<&BotProfile>,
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
    if runtime_mode_exceeds(&sender.engine.runtime_mode, &recipient.engine.runtime_mode) {
        axes.push("runtimeMode".into());
    }
    if BotTools::narrowed(
        recipient_bot.and_then(|b| b.tools.as_ref()),
        sender_bot.and_then(|b| b.tools.as_ref()),
    ) {
        axes.push("tools".into());
    }
    // Access, accounts and tool lists of external servers: the recipient would make the call the sender may not.
    if BotConnectorBindings::narrowed(
        recipient_bot.and_then(|b| b.connectors.as_ref()),
        sender_bot.and_then(|b| b.connectors.as_ref()),
    ) {
        axes.push("connectors".into());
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

/// Returns `true` when `source` came from an external messaging channel (Slack, Discord, Telegram,
/// or a sidecar slot).
pub fn is_external_channel_source(source: &InputSource) -> bool {
    goat2_host_channels::provenance::is_external_source(source)
}

/// Fail-closed check: returns `true` only when `input` was authored directly by a person in the
/// desktop/web/mobile UI (locally or relayed via `ui_thread_control`), never by an agent, MCP,
/// remote peer send, child/system wake, or external channel.
pub fn is_person_authored_input(input: &InputAccepted) -> bool {
    input.from == InputSource::User
        && input.kind.is_none()
        && input.created_by.as_ref().is_none_or(|a| *a == Actor::User)
        && input.sender_thread_id.is_none()
        && input
            .creation_source
            .as_ref()
            .is_none_or(|s| *s == CreationSource::Web || *s == CreationSource::Mobile)
}

/// Fail-closed check: returns `true` only when `card` is a top-level `FullAccess` `User` thread
/// (not Plan mode, not a worker/bot/side-chat/fork) whose own origin is a remote launch.
pub fn is_full_access_remote_launch_user_card(card: &ThreadCard, in_plan_mode: bool) -> bool {
    card.kind == ThreadKind::User
        && card.parent.is_none()
        && card.side_chat_of.is_none()
        && card.forked_from.is_none()
        && card.bot_id.is_none()
        && card.engine.runtime_mode == RuntimeMode::FullAccess
        && !in_plan_mode
        && !crate::core::is_plan_mode_card(card)
        && card
            .launched_by
            .as_ref()
            .is_some_and(|launch| launch.environment_id.is_some())
}

/// Fail-closed check over a thread's durable log: returns `true` iff `run_id` has **exactly one**
/// `LogEvent::RunStarted` with non-empty `input_ids`, every starting input is person-authored, and
/// every `LogEvent::InputSteering` and `LogEvent::InputDelivered` for `run_id` also resolves to a
/// person-authored `LogEvent::InputAccepted`.
pub fn is_person_driven_run_in_log(lines: &[LogLine], run_id: &RunId) -> bool {
    is_person_driven_run(lines.iter().map(|line| &line.event), run_id)
}

/// [is_person_driven_run_in_log] over the log's events, in log order.
pub fn is_person_driven_run<'a>(
    events: impl Iterator<Item = &'a LogEvent> + Clone,
    run_id: &RunId,
) -> bool {
    let mut accepted: HashMap<&InputId, &InputAccepted> = HashMap::new();
    let mut started_ids: Option<&[InputId]> = None;
    let mut started_count: usize = 0;

    for event in events.clone() {
        match event {
            LogEvent::InputAccepted(input) => {
                accepted.insert(&input.input_id, input);
            }
            LogEvent::RunStarted(start) if start.run_id == *run_id => {
                started_count += 1;
                started_ids = Some(start.input_ids.as_slice());
            }
            _ => {}
        }
    }

    if started_count != 1 {
        return false;
    }
    let Some(ids) = started_ids else {
        return false;
    };
    if ids.is_empty() {
        return false;
    }
    let is_person = |id: &InputId| {
        accepted
            .get(id)
            .is_some_and(|input| is_person_authored_input(input))
    };
    if !ids.iter().all(is_person) {
        return false;
    }
    for event in events {
        match event {
            LogEvent::InputSteering(steer)
                if steer.run_id == *run_id && !is_person(&steer.input_id) =>
            {
                return false;
            }
            LogEvent::InputDelivered(delivered)
                if delivered.run_id == *run_id && !is_person(&delivered.input_id) =>
            {
                return false;
            }
            _ => {}
        }
    }
    true
}

/// Whether a person's inputs started `run_id`, as `thread.send` asks it: every input its first
/// `run.started` names was accepted from the person's side and not created by an agent or a system.
/// Looser than [is_person_driven_run]: later starts of the run, steered inputs, the sender thread
/// and the input kind do not count, and one matching acceptance of an input is enough.
pub fn is_person_started_run<'a>(
    events: impl Iterator<Item = &'a LogEvent> + Clone,
    run_id: &RunId,
) -> bool {
    let ids = events.clone().find_map(|event| match event {
        LogEvent::RunStarted(start) if start.run_id == *run_id => Some(&start.input_ids),
        _ => None,
    });
    let from_person = |id: &InputId| {
        events.clone().any(|event| match event {
            LogEvent::InputAccepted(input) => {
                id == &input.input_id
                    && input.from == InputSource::User
                    && !matches!(input.created_by, Some(Actor::Agent | Actor::System))
                    && !matches!(
                        input.creation_source,
                        Some(CreationSource::Mcp | CreationSource::Server)
                    )
            }
            _ => false,
        })
    };
    ids.is_some_and(|ids| !ids.is_empty() && ids.iter().all(from_person))
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{
        DeliveredAs, DeliveryOutcome, InputDelivered, InputKind, InputMode, InputSteering,
        RunStarted,
    };

    fn line(seq: u64, event: LogEvent) -> LogLine {
        LogLine {
            v: 1,
            seq,
            at: "2026-12-14T00:00:00Z".into(),
            event,
        }
    }

    fn accepted(
        id: &str,
        from: InputSource,
        created_by: Option<Actor>,
        creation_source: Option<CreationSource>,
    ) -> InputAccepted {
        InputAccepted {
            input_id: InputId::new(id),
            from,
            mode: InputMode::Followup,
            text: "hi".into(),
            attachments: vec![],
            context_records: vec![],
            client_request_id: format!("k-{id}"),
            created_by,
            sender_thread_id: None,
            creation_source,
            kind: None,
            source: None,
            request_hash: None,
            starts_run: true,
            model_override: None,
            quoted_message: None,
            trigger: None,
        }
    }

    #[test]
    fn person_authored_input_whitelist_rejects_non_person_sources() {
        assert!(is_person_authored_input(&accepted(
            "u1",
            InputSource::User,
            None,
            None
        )));
        assert!(is_person_authored_input(&accepted(
            "u2",
            InputSource::User,
            Some(Actor::User),
            Some(CreationSource::Web)
        )));
        assert!(is_person_authored_input(&accepted(
            "u3",
            InputSource::User,
            Some(Actor::User),
            Some(CreationSource::Mobile)
        )));
        assert!(!is_person_authored_input(&accepted(
            "a1",
            InputSource::System,
            Some(Actor::Agent),
            Some(CreationSource::Mcp)
        )));
        assert!(!is_person_authored_input(&accepted(
            "a2",
            InputSource::User,
            Some(Actor::Agent),
            None
        )));
        assert!(!is_person_authored_input(&accepted(
            "a3",
            InputSource::User,
            None,
            Some(CreationSource::Mcp)
        )));
        assert!(!is_person_authored_input(&accepted(
            "a4",
            InputSource::User,
            None,
            Some(CreationSource::Unknown("other".into()))
        )));
        let mut with_sender = accepted("a5", InputSource::User, None, None);
        with_sender.sender_thread_id = Some(ThreadId::new("thr_x"));
        assert!(!is_person_authored_input(&with_sender));
        let mut with_kind = accepted("a6", InputSource::User, None, None);
        with_kind.kind = Some(InputKind::MergeBack);
        assert!(!is_person_authored_input(&with_kind));
    }

    #[test]
    fn sidecar_source_is_an_external_channel() {
        let sidecar = InputSource::Sidecar {
            slot_id: "relay-1".into(),
            slot_name: None,
            platform_name: None,
            sender_id: "sender-1".into(),
            sender_name: None,
            conversation_id: Some("conversation-1".into()),
            room_name: None,
            is_direct_message: None,
            event_key: "event-1".into(),
        };
        assert!(is_external_channel_source(&sidecar));
        assert!(!is_person_authored_input(&accepted(
            "sidecar-1",
            sidecar,
            None,
            None
        )));
    }

    #[test]
    fn person_driven_run_rejects_duplicate_run_started_and_untrusted_steers_or_deliveries() {
        let run = RunId::new("run_1");
        let ok_lines = vec![
            line(
                1,
                LogEvent::InputAccepted(accepted("i1", InputSource::User, None, None)),
            ),
            line(
                2,
                LogEvent::RunStarted(RunStarted {
                    run_id: run.clone(),
                    input_ids: vec![InputId::new("i1")],
                    generation: 1,
                    engine_ref: None,
                }),
            ),
            line(
                3,
                LogEvent::InputAccepted(accepted("i2", InputSource::User, None, None)),
            ),
            line(
                4,
                LogEvent::InputSteering(InputSteering {
                    input_id: InputId::new("i2"),
                    run_id: run.clone(),
                }),
            ),
        ];
        assert!(is_person_driven_run_in_log(&ok_lines, &run));

        // Duplicate RunStarted fails closed.
        let mut dup = ok_lines.clone();
        dup.push(line(
            5,
            LogEvent::RunStarted(RunStarted {
                run_id: run.clone(),
                input_ids: vec![InputId::new("i1")],
                generation: 1,
                engine_ref: None,
            }),
        ));
        assert!(!is_person_driven_run_in_log(&dup, &run));

        // Untrusted InputSteering taints the run.
        let mut steered = ok_lines.clone();
        steered.push(line(
            5,
            LogEvent::InputAccepted(accepted(
                "bad",
                InputSource::System,
                Some(Actor::Agent),
                Some(CreationSource::Mcp),
            )),
        ));
        steered.push(line(
            6,
            LogEvent::InputSteering(InputSteering {
                input_id: InputId::new("bad"),
                run_id: run.clone(),
            }),
        ));
        assert!(!is_person_driven_run_in_log(&steered, &run));

        // Untrusted InputDelivered (Turn or Steer) taints the run.
        let mut delivered = ok_lines;
        delivered.push(line(
            5,
            LogEvent::InputAccepted(accepted(
                "bad_d",
                InputSource::System,
                Some(Actor::Agent),
                Some(CreationSource::Mcp),
            )),
        ));
        delivered.push(line(
            6,
            LogEvent::InputDelivered(InputDelivered {
                input_id: InputId::new("bad_d"),
                run_id: run.clone(),
                delivered_as: DeliveredAs::Turn,
                outcome: DeliveryOutcome::Accepted,
            }),
        ));
        assert!(!is_person_driven_run_in_log(&delivered, &run));
    }
}
