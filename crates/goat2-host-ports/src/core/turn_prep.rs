//! Pure turn input classification and plan-mode messaging helpers (moved from goat2-host-core).

use std::ops::Range;

use goat2_contracts::{Actor, InputSource, ProviderInstanceId, QueuedInput};
use goat2_engine_api::EngineInput;

/// True when a queued input is locally authored by a person or explicitly sent by an agent via
/// GOAT tools, and therefore allowed to carry `$skill` expansions and structured composer context.
pub fn is_trusted_context_input(q: &QueuedInput) -> bool {
    matches!(q.source, InputSource::User) || matches!(q.created_by, Some(Actor::Agent))
}

/// True when the queued text is its author's own words, so a `$name` in it may run a provider's
/// native skill: a local person's message, or one a local GOAT agent sent naming its own thread.
/// A peer's launch or send and an outside MCP client's message name no local sender thread, and
/// a peer's text carries host-added notes (the reporting note, the sender note), so their
/// mentions never dispatch natively; the host still injects its own skills for them.
pub fn is_native_skill_author(q: &QueuedInput) -> bool {
    match q.created_by {
        Some(Actor::Agent) => q.sender_thread_id.is_some(),
        _ => matches!(q.source, InputSource::User),
    }
}

pub fn prepare_turn_source(
    input: &mut EngineInput,
    original: &str,
) -> (Option<Range<usize>>, bool) {
    let range = input
        .source_range
        .clone()
        .filter(|range| input.text.get(range.clone()) == Some(original));
    let can_dispatch = range.is_some() && input.verified_authored_range().ok().flatten().is_some();
    if !can_dispatch {
        input.authored_range = None;
        input.authored_text = None;
    }
    (range, can_dispatch)
}

pub fn plan_unsupported_msg(
    provider: &ProviderInstanceId,
    supported: bool,
    reason: Option<&str>,
) -> Option<String> {
    (!supported).then(|| {
        let r = reason.unwrap_or("Plan mode is unsupported");
        format!("plan_mode_unsupported: Provider {provider} cannot enforce Plan mode: {r}")
    })
}
