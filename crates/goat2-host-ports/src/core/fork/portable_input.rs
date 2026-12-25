//! The input that carries a fork's history to an engine (moved from goat2-host-core actor.rs).

use goat2_contracts::{InputId, LogEvent, ThreadId};
use goat2_host_kit::util::new_id;

/// The first input of a fork whose engine cannot fork: its source rendered as text. None once it ran.
pub fn portable_fork_input(
    store: &dyn goat2_host_store::ThreadStore,
    target: &ThreadId,
    lineage: &goat2_contracts::ForkedFrom,
) -> Result<Option<goat2_engine_api::EngineInput>, String> {
    let target_lines =
        super::source::read_source_lines(store, target).map_err(|err| err.message.clone())?;
    let created = target_lines
        .first()
        .filter(|line| line.seq == 1)
        .and_then(|line| match &line.event {
            LogEvent::ThreadCreated(created) => Some(created),
            _ => None,
        })
        .ok_or_else(|| "cannot read fork target creation".to_string())?;
    if created.engine_ref.is_some()
        || target_lines.iter().any(|line| {
            matches!(
                line.event,
                LogEvent::RunAccepted(_) | LogEvent::SessionCleared(_)
            )
        })
    {
        return Ok(None);
    }
    let lines = super::source::read_source_lines(store, &lineage.thread_id)
        .map_err(|err| err.message.clone())?;
    let text = super::history::portable_context(store, lineage, &lines, None)
        .map_err(|err| err.message.clone())?;
    Ok(Some(goat2_engine_api::EngineInput {
        authored_text: None,
        authored_range: None,
        source_range: None,
        native_skills: None,
        kind: goat2_engine_api::EngineInputKind::Prompt,
        input_id: InputId::new(new_id("fork_context")),
        text,
        attachments: Vec::new(),
    }))
}
