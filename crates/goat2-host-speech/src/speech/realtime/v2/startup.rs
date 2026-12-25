//! Provider startup only. The session recorder never sees workspace history.
use super::{
    Binding, Code, ConversationTextRole, Id, LivePermission, LiveResult, LiveV2Observation,
    LiveV2Offer, LiveV2Start, Port, Role, ThreadRealtimeInitialItem, Transport,
};
use crate::speech::{
    live_action::LiveContextItem,
    realtime::{self, page_text},
};

pub(super) fn transport(req: &LiveV2Start) -> LiveResult<Transport> {
    let verified = |offer: &goat2_contracts::LiveV2Sdp, kind| {
        realtime::sdp::verify_dtls_fingerprint(offer.as_str())
            .map(|()| kind)
            .map_err(|_| Code::InvalidFrame)
    };
    match &req.media {
        LiveV2Offer::CodexWebrtc { offer } => verified(offer, Transport::CodexWebrtc),
        LiveV2Offer::OpenaiWebrtc { offer } => verified(offer, Transport::OpenaiWebrtc),
        LiveV2Offer::GeminiPcm { sample_rate_hz, .. } if sample_rate_hz.get() == 16000 => {
            Ok(Transport::GeminiPcm)
        }
        LiveV2Offer::XaiPcm { sample_rate_hz, .. }
            if sample_rate_hz.get() == 16000 || sample_rate_hz.get() == 24000 =>
        {
            Ok(Transport::XaiPcm)
        }
        LiveV2Offer::LocalStt { sample_rate_hz, .. }
            if (8000..=48000).contains(&sample_rate_hz.get()) =>
        {
            Ok(Transport::LocalStt)
        }
        _ => Err(Code::InvalidFrame),
    }
}

/// A provider's answer that names no usable certificate is a provider failure, never handed to the page.
pub(super) fn answer(sdp: String) -> LiveResult<goat2_contracts::LiveV2Sdp> {
    realtime::sdp::verify_dtls_fingerprint(&sdp).map_err(|_| Code::ProviderError)?;
    goat2_contracts::LiveV2Sdp::new(sdp).ok_or(Code::ProviderError)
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
        && port.may_send_to_vendor(binding.scope.selected.as_str(), vendor(kind))
        && let Some(subscription) = &mut binding.subscription
    {
        port.authorize(&binding.scope, LivePermission::Read).await?;
        items = initial_items(subscription.initial_context().await?);
        port.authorize(&binding.scope, LivePermission::Read).await?;
    }
    Ok(items)
}

/// Turns true when a call whose page talks to the vendor itself has to end. Also whether that page may
/// quote chats of linked machines, which only a page on this machine (`tell`) hears.
pub(super) fn page_call(
    kind: Transport,
    port: Option<&Port>,
    tell: bool,
) -> LiveResult<(super::Cancel, bool)> {
    match port {
        Some(port) if kind == Transport::OpenaiWebrtc => {
            page_text::PageCall::admit(port.clone(), page_text::OPENAI, tell)
                .map(|call| {
                    let linked = call.linked_chats_allowed();
                    (Some(call.watch()), linked)
                })
                .ok_or(Code::NotAllowed)
        }
        _ => Ok((None, false)),
    }
}

/// Who hears a call on this transport.
fn vendor(kind: Transport) -> &'static str {
    match kind {
        Transport::CodexWebrtc => "codex",
        Transport::OpenaiWebrtc => page_text::OPENAI,
        Transport::GeminiPcm => "live-voice:gemini",
        Transport::XaiPcm => "live-voice:xai",
        Transport::LocalStt => "local",
    }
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

#[test]
fn startup_history_charges_utf8_framing_to_the_budget() {
    use realtime::{MAX_INITIAL_ITEMS_COUNT, MAX_INITIAL_ITEMS_TOTAL_BYTES};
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
}
