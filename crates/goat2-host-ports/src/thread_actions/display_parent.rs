//! Display-only ancestry. Ownership, wake delivery and authorization use the original lineage.
use super::{HashSet, Reason, Refusal, ThreadCard, ThreadChanged, ThreadId};
use crate::core::cross_thread::runtime_mode_exceeds;
use goat2_contracts::RuntimeMode;

fn eligible(card: &ThreadCard, ceiling: Option<&RuntimeMode>) -> Result<(), Refusal> {
    if ceiling.is_some_and(|mode| runtime_mode_exceeds(mode, &card.engine.runtime_mode)) {
        return Err(Refusal::new(
            Reason::RuntimeModeEscalationDenied,
            "Thread exceeds the caller's runtime mode.",
        ));
    }
    if card.archived_at.is_some() || card.parent.is_some() || card.side_chat_of.is_some() {
        return Err(Refusal::new(
            Reason::NotAllowed,
            "Only active sidebar threads can be grouped.",
        ));
    }
    Ok(())
}

pub fn missing() -> Refusal {
    Refusal::new(
        Reason::ThreadNotFound,
        "Thread or display ancestor unavailable.",
    )
}

/// Called inside the source decision under the host's display-move and destination locks.
/// Resolve hidden subagent launchers to the owner row, exactly as the launch fold does.
pub fn decide(
    source: &ThreadCard,
    parent: Option<&ThreadId>,
    source_ceiling: Option<&RuntimeMode>,
    parent_ceiling: Option<&RuntimeMode>,
    local_node: Option<&str>,
    lookup: impl Fn(&ThreadId) -> Option<ThreadCard>,
) -> Result<Option<ThreadChanged>, Refusal> {
    eligible(source, source_ceiling)?;
    let mut seen = HashSet::from([source.id.clone()]);
    let mut next = parent.cloned();
    while let Some(id) = next {
        if seen.len() > 256 || !seen.insert(id.clone()) {
            return Err(Refusal::new(
                Reason::NotAllowed,
                "Circular or too deep thread grouping.",
            ));
        }
        let card = lookup(&id).ok_or_else(missing)?;
        if Some(&id) == parent {
            eligible(&card, parent_ceiling)?;
        }
        next = if let Some(owner) = card.parent {
            Some(owner.thread_id)
        } else if let Some(edge) = card.organized_parent_thread_id {
            edge
        } else if let Some(launch) = card.launched_by {
            if launch
                .environment_id
                .as_ref()
                .is_some_and(|machine| Some(machine.as_str()) != local_node)
            {
                return Err(missing());
            }
            Some(ThreadId::from(launch.thread_id.as_str()))
        } else {
            None
        };
    }
    if source
        .organized_parent_thread_id
        .as_ref()
        .map(Option::as_ref)
        == Some(parent)
        || (parent.is_none()
            && source.organized_parent_thread_id.is_none()
            && source.launched_by.is_none())
    {
        return Ok(None);
    }
    Ok(Some(ThreadChanged {
        organized_parent_thread_id: Some(parent.cloned()),
        ..Default::default()
    }))
}
