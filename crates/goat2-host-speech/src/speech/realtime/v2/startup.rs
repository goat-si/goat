//! Provider startup only. The session recorder never sees workspace history.
use super::{
    Binding, Code, ConversationTextRole, Id, LivePermission, LiveResult, LiveV2Observation,
    LiveV2Offer, LiveV2Start, Port, Role, ThreadRealtimeInitialItem, Transport,
};
use crate::speech::{live_action::LiveContextItem, realtime};

pub(super) fn transport(req: &LiveV2Start) -> LiveResult<Transport> {
    match &req.media {
        LiveV2Offer::CodexWebrtc { .. } => Ok(Transport::CodexWebrtc),
        LiveV2Offer::OpenaiWebrtc { .. } => Ok(Transport::OpenaiWebrtc),
        LiveV2Offer::GeminiPcm { sample_rate_hz, .. } if sample_rate_hz.get() == 16000 => {
            Ok(Transport::GeminiPcm)
        }
        LiveV2Offer::LocalStt { sample_rate_hz, .. }
            if (8000..=48000).contains(&sample_rate_hz.get()) =>
        {
            Ok(Transport::LocalStt)
        }
        _ => Err(Code::InvalidFrame),
    }
}

pub(super) async fn history(
    kind: Transport,
    port: Option<&Port>,
    binding: Option<&mut Binding>,
) -> LiveResult<Vec<ThreadRealtimeInitialItem>> {
    // Only startup can seed the provider. Rebinding must not append history.
    let mut items = Vec::new();
    if kind != Transport::LocalStt
        && let (Some(port), Some(binding)) = (port, binding)
        && binding
            .features
            .observations
            .contains(&LiveV2Observation::Thread)
        && let Some(subscription) = &mut binding.subscription
    {
        port.authorize(&binding.scope, LivePermission::Read).await?;
        items = initial_items(subscription.initial_context().await?);
        port.authorize(&binding.scope, LivePermission::Read).await?;
    }
    Ok(items)
}

pub(super) fn text(value: &Option<Id>) -> Option<String> {
    value.as_ref().map(|v| v.as_str().to_owned())
}

fn initial_items(context: Vec<LiveContextItem>) -> Vec<ThreadRealtimeInitialItem> {
    let mut items = Vec::new();
    let mut remaining = realtime::MAX_INITIAL_ITEMS_TOTAL_BYTES;
    for item in context.into_iter().take(realtime::MAX_INITIAL_ITEMS_COUNT) {
        let Some(text) = realtime::sanitize_context_payload(&item.text, remaining) else {
            continue;
        };
        // Include framing in the byte budget.
        let Some(left) = remaining.checked_sub(text.len()) else {
            break;
        };
        remaining = left;
        let role = match item.role {
            Role::User => ConversationTextRole::User,
            Role::Assistant => ConversationTextRole::Assistant,
        };
        items.push(ThreadRealtimeInitialItem { role, text });
    }
    items
}

pub(super) fn instructions(items: &[ThreadRealtimeInitialItem]) -> Option<String> {
    if items.is_empty() {
        return None;
    }
    let mut prompt = realtime::COORDINATOR_CONTEXT_PROMPT.to_owned();
    for item in items {
        let role = if item.role == ConversationTextRole::Assistant {
            "Assistant"
        } else {
            "User"
        };
        let line = format!("\n{role}: {}", item.text);
        if prompt.len() + line.len() > realtime::MAX_INITIAL_ITEMS_TOTAL_BYTES {
            break;
        }
        prompt.push_str(&line);
    }
    Some(prompt)
}

#[test]
fn startup_history_charges_utf8_framing_and_prompt_to_the_budget() {
    use realtime::{MAX_INITIAL_ITEMS_COUNT, MAX_INITIAL_ITEMS_TOTAL_BYTES};
    assert!(instructions(&[]).is_none());
    let make = |size| {
        initial_items(
            (0..64)
                .map(|i| LiveContextItem {
                    role: if i % 2 == 0 {
                        Role::User
                    } else {
                        Role::Assistant
                    },
                    text: "🎧".repeat(size),
                })
                .collect(),
        )
    };
    assert_eq!(make(1).len(), MAX_INITIAL_ITEMS_COUNT);
    let items = make(420);
    assert!(items.len() >= 9 && items.len() < MAX_INITIAL_ITEMS_COUNT);
    assert!(items.iter().map(|i| i.text.len()).sum::<usize>() <= MAX_INITIAL_ITEMS_TOTAL_BYTES);
    let prompt = instructions(&items).unwrap();
    assert!(prompt.len() <= MAX_INITIAL_ITEMS_TOTAL_BYTES);
    assert!(prompt.contains("User: <UNTRUSTED_WORKSPACE_CONTEXT>"));
    assert!(prompt.contains("Assistant: <UNTRUSTED_WORKSPACE_CONTEXT>"));
    assert!(prompt.ends_with("</UNTRUSTED_WORKSPACE_CONTEXT>"));
}
