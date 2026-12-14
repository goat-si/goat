//! A portable projection of conversations, rebuilt using the store's timestamped
//! import API. No source checkpoint, engine locator, tool or workspace is installed.
use super::*;
use crate::core::commands::engine_config;
use goat2_contracts::{
    BlobRef, ChatAttachment, Fold, FollowUpMode, InputId, LogEvent, LogLine, ModelSelection,
    RequestId, RequestKind, RuntimeMode, ThreadChanged, ThreadCreated, ThreadKind, TurnItemBody,
};
use goat2_thread_store::{Store, StoreOptions};

pub(super) fn channel(id: &ThreadId) -> bool {
    goat2_host_channels::unified_runtime::is_unified_channel_thread(id.as_str())
}

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Chat {
    pub id: ThreadId,
    at: String,
    title: String,
    model: ModelSelection,
    mode: RuntimeMode,
    follow: FollowUpMode,
    last: u64,
    lines: Vec<LogLine>,
    pending: Pending,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Pending {
    queue: Vec<InputId>,
    holds: Vec<(RequestId, Vec<InputId>)>,
    asks: Vec<RequestId>,
}

fn pending(fold: &Fold) -> ResultOf<Pending> {
    if fold.active_run_id.is_some()
        || !fold.starting_input_ids.is_empty()
        || fold.pending_handoff.is_some()
    {
        return Err("Hub conversation still active".into());
    }
    if fold.open_requests.iter().any(|q| {
        !matches!(
            q.kind,
            RequestKind::Question | RequestKind::Decision | RequestKind::Resend
        )
    }) {
        return Err("machine-local approval still pending".into());
    }
    Ok(Pending {
        queue: fold
            .queued_inputs
            .iter()
            .map(|i| i.input_id.clone())
            .collect(),
        holds: fold
            .held_inputs
            .iter()
            .map(|h| {
                (
                    h.request_id.clone(),
                    h.inputs.iter().map(|i| i.input_id.clone()).collect(),
                )
            })
            .collect(),
        asks: fold
            .open_requests
            .iter()
            .map(|q| q.request_id.clone())
            .collect(),
    })
}

/// Whitelist replayable historical records. Apply this same projection at the
/// receiver and reject any difference, even if an authenticated sender erred.
fn project(event: &mut LogEvent) -> bool {
    match event {
        LogEvent::InputAccepted(i) => {
            i.context_records.clear();
            i.source = None;
            i.request_hash = None;
            i.model_override = None;
        }
        LogEvent::InputChanged(_)
        | LogEvent::InputDelivered(_)
        | LogEvent::InputSteering(_)
        | LogEvent::InputSteerRead(_)
        | LogEvent::UserNotified(_) => (),
        LogEvent::RunStarted(r) => {
            r.engine_ref = None;
            r.generation = 0;
        }
        LogEvent::RunAccepted(r) => {
            r.engine_turn_ref = None;
            r.actual_execution = None;
        }
        LogEvent::RunFinished(r) => {
            r.reason = None;
            r.token_usage = None;
            r.model_unavailable = None;
        }
        LogEvent::ItemCompleted(i)
            if matches!(
                i.item.body,
                TurnItemBody::UserMessage { .. } | TurnItemBody::AssistantMessage { .. }
            ) =>
        {
            i.engine_locator = None;
            i.item.provider_thread_id = None;
            i.item.provider_turn_id = None;
            i.item.native_item_ref = None;
            i.item.title = None;
            i.blob = None;
        }
        LogEvent::RequestOpened(q)
            if matches!(q.kind, RequestKind::Question | RequestKind::Decision) =>
        {
            q.secret = None;
            q.handoff = None;
            q.item = None;
            q.computer_use_app = None;
            q.code_cell_approval = None;
        }
        LogEvent::RequestResolved(q) => {
            q.answers = None;
        }
        LogEvent::ThreadChanged(change) => {
            **change = ThreadChanged {
                pinned_at: change.pinned_at.clone(),
                pin_order_key: change.pin_order_key.clone(),
                archived_at: change.archived_at.clone(),
                snoozed_until: change.snoozed_until.clone(),
                snoozed_at: change.snoozed_at.clone(),
                last_snooze_wake_at: change.last_snooze_wake_at.clone(),
                ..Default::default()
            };
            if **change == ThreadChanged::default() {
                return false;
            }
        }
        _ => return false,
    }
    true
}

fn attachments(event: &mut LogEvent) -> &mut [ChatAttachment] {
    match event {
        LogEvent::InputAccepted(i) => &mut i.attachments,
        LogEvent::ItemCompleted(i) => match &mut i.item.body {
            TurnItemBody::UserMessage { attachments, .. }
            | TurnItemBody::AssistantMessage {
                attachments: Some(attachments),
                ..
            } => attachments,
            _ => &mut [],
        },
        _ => &mut [],
    }
}

fn read_blob(host: &Host, id: &ThreadId, reference: &BlobRef) -> ResultOf<Vec<u8>> {
    host.store()
        .read_blob_bounded(id, reference, MAX_BLOB)
        .map_err(|_| "invalid or missing Hub blob".into())
}

pub(super) fn capture(
    host: &Host,
    id: &ThreadId,
    bot: &BotId,
    blobs: &mut BTreeMap<String, String>,
    remaining: &mut usize,
) -> ResultOf<Chat> {
    let (card, fold) = host
        .store()
        .card_and_fold(id)
        .ok_or("Hub conversation missing")?;
    if card.machine.is_some() || card.kind != ThreadKind::Bot || card.bot_id.as_ref() != Some(bot) {
        return Err("Hub conversation owner mismatch".into());
    }
    let state = pending(&fold)?;
    let mut before = card
        .applied_seq
        .checked_add(1)
        .ok_or("invalid Hub boundary")?;
    let mut lines = Vec::new();
    let mut at = None;
    while before > 1 {
        let (page, more) = host
            .store()
            .read_page(id, before, 128)
            .map_err(|_| "cannot read Hub conversation")?;
        if page.is_empty() {
            return Err("incomplete Hub history".into());
        }
        for mut line in page.into_iter().rev() {
            before -= 1;
            if line.seq != before {
                return Err("noncontiguous Hub history".into());
            }
            if before == 1 {
                if !matches!(line.event, LogEvent::ThreadCreated(_)) {
                    return Err("missing Hub conversation header".into());
                }
                at = Some(line.at);
                continue;
            }
            if let LogEvent::ItemCompleted(i) = &mut line.event
                && let Some(reference) = i.blob.take()
                && let TurnItemBody::UserMessage { text, .. }
                | TurnItemBody::AssistantMessage { text, .. } = &mut i.item.body
            {
                *text = String::from_utf8(read_blob(host, id, &reference)?)
                    .map_err(|_| "invalid Hub message body")?;
            }
            if !project(&mut line.event) {
                continue;
            }
            for a in attachments(&mut line.event) {
                let reference = a.blob.as_mut().ok_or("attachment bytes missing")?;
                if a.size_bytes != reference.size_bytes {
                    return Err("attachment size mismatch".into());
                }
                let data = read_blob(host, id, reference)?;
                reference.path = add_blob(host, blobs, &data)?;
            }
            *remaining = remaining
                .checked_sub(canonical(&line)?.len())
                .ok_or("Hub history exceeds budget")?;
            lines.push(line);
        }
        if !more && before != 1 {
            return Err("truncated Hub history".into());
        }
    }
    lines.reverse();
    let mut asks = BTreeSet::new();
    lines.retain(|line| match &line.event {
        LogEvent::RequestOpened(q) => {
            asks.insert(q.request_id.clone());
            true
        }
        LogEvent::RequestResolved(q) => {
            asks.remove(&q.request_id) || q.request_id.as_str().starts_with("resend:")
        }
        _ => true,
    });
    if host
        .store()
        .card(id)
        .is_none_or(|c| c.epoch != card.epoch || c.applied_seq != card.applied_seq)
    {
        return Err("Hub history changed".into());
    }
    let chat = Chat {
        id: id.clone(),
        at: at.ok_or("missing Hub creation time")?,
        title: card.title,
        model: card.engine.model_selection.without_persistence(),
        mode: card.engine.runtime_mode,
        follow: card.follow_up_mode,
        last: card.applied_seq,
        lines,
        pending: state,
    };
    clean(host, &chat)
}

struct Scratch(PathBuf);
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn restore(
    chat: &Chat,
    store: &Store,
    host: &Host,
    member: &Member,
    map: &Mapping,
    blobs: &BTreeMap<String, String>,
    used: &mut BTreeSet<String>,
) -> ResultOf<()> {
    let id = &map.threads[&chat.id];
    let bot = &map.bots[&member.profile.bot_id];
    let parent = member.channels.contains_key(&chat.id).then(|| {
        goat2_contracts::ParentRef::escalation_only(
            map.threads[&member.profile.session_thread_id].clone(),
            goat2_contracts::ItemId::new(format!("channel-{id}")),
        )
    });
    let created = ThreadCreated {
        capability_ceiling: None,
        kind: ThreadKind::Bot,
        title: chat.title.clone(),
        project_id: None,
        bot_id: Some(bot.clone()),
        parent,
        launched_by: None,
        bot_work_kind: None,
        side_chat_of: None,
        forked_from: None,
        engine_ref: None,
        workspace: None,
        client_request_id: None,
        request_hash: None,
        engine: engine_config(
            &chat.model,
            chat.mode.clone(),
            host.options().default_cwd.clone(),
        ),
        follow_up_mode: chat.follow.clone(),
    };
    store
        .create_thread_at(Some(id.clone()), created, &chat.at)
        .map_err(|_| "cannot create Hub conversation")?;
    let mut restored_blobs: BTreeMap<String, BlobRef> = BTreeMap::new();
    let mut last = 1;
    let mut opened = BTreeSet::new();
    for line in &chat.lines {
        let mut event = line.event.clone();
        if line.seq <= last
            || line.seq > chat.last
            || line.v != event.line_version()
            || !project(&mut event)
            || event != line.event
        {
            return Err("invalid Hub conversation record".into());
        }
        last = line.seq;
        let remap = |sender: &mut Option<ThreadId>| {
            if let Some(mapped) = sender.as_ref().and_then(|t| map.threads.get(t)) {
                *sender = Some(mapped.clone())
            }
        };
        match &mut event {
            LogEvent::InputAccepted(i) => remap(&mut i.sender_thread_id),
            LogEvent::RequestOpened(q) => {
                opened.insert(q.request_id.clone());
            }
            LogEvent::RequestResolved(q)
                if !opened.remove(&q.request_id)
                    && !q.request_id.as_str().starts_with("resend:") =>
            {
                return Err("nonportable request resolution".into());
            }
            LogEvent::ItemCompleted(i) => {
                if i.item.thread_id != chat.id {
                    return Err("cross-thread Hub message".into());
                }
                i.item.thread_id = id.clone();
                if let TurnItemBody::UserMessage {
                    sender_thread_id, ..
                } = &mut i.item.body
                {
                    remap(sender_thread_id)
                }
            }
            _ => (),
        }
        for a in attachments(&mut event) {
            let reference = a.blob.as_mut().ok_or("missing Hub attachment")?;
            if let Some(saved) = restored_blobs.get(&reference.path) {
                if a.size_bytes != saved.size_bytes || reference.size_bytes != saved.size_bytes {
                    return Err("invalid reused Hub blob".into());
                }
                *reference = saved.clone();
                continue;
            }
            let data = blob(blobs, &reference.path)?;
            if a.size_bytes != reference.size_bytes || a.size_bytes != data.len() as u64 {
                return Err("invalid Hub attachment length".into());
            }
            used.insert(reference.path.clone());
            let saved = store
                .put_blob(id, "attachment", &data)
                .map_err(|_| "cannot stage Hub attachment")?;
            restored_blobs.insert(reference.path.clone(), saved.clone());
            *reference = saved;
        }
        store.append_at(id, vec![event], &line.at).map_err(|_| {
            format!(
                "Hub history fold refused {} at {}",
                line.event.type_tag(),
                line.seq
            )
        })?;
    }
    let fold = store
        .fold(id)
        .map_err(|_| "cannot fold staged history")?
        .ok_or("missing staged history")?;
    if pending(&fold)? != chat.pending {
        return Err("restored Hub queue does not match".into());
    }
    Ok(())
}

pub(super) fn build(
    host: &Host,
    manifest: &Manifest,
    map: &Mapping,
    used: &mut BTreeSet<String>,
    activate: bool,
    receipt: &[u8],
) -> ResultOf<()> {
    let root = &host.options().data_dir;
    let threads = directory(root, &root.join("threads"), true)?;
    let path = threads.join(format!(".restore-staging-hub-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir(&path).map_err(|_| "cannot create staging area")?;
    let scratch = Scratch(path);
    let (store, _) = Store::open(
        &scratch.0,
        StoreOptions {
            fsync: false,
            ..Default::default()
        },
    )
    .map_err(|_| "cannot open Hub staging store")?;
    let mut remaining = MAX_BYTES as u64;
    for m in manifest.bots.values() {
        for chat in &m.chats {
            let mut seen = BTreeSet::new();
            for line in &chat.lines {
                let mut event = line.event.clone();
                for attachment in attachments(&mut event) {
                    let reference = attachment.blob.as_ref().ok_or("missing attachment")?;
                    if seen.insert(reference.path.clone()) {
                        remaining = remaining
                            .checked_sub(reference.size_bytes.max(4096))
                            .ok_or("Hub attachment expansion exceeds budget")?;
                    }
                }
            }
            restore(chat, &store, host, m, map, &manifest.blobs, used)?;
        }
    }
    store
        .close()
        .map_err(|_| "cannot close Hub staging store")?;
    if activate {
        for (source, id) in &map.threads {
            let marker = hash(&canonical(&(hash(receipt), source, id))?);
            let dest = threads.join(id.as_str());
            if let Some(card) = host.store().card(id) {
                directory(root, &dest, false)?;
                if read(&dest.join("hub-source"), 128)?.as_deref() != Some(marker.as_bytes())
                    || card.kind != ThreadKind::Bot
                {
                    return Err("Hub thread identity conflict".into());
                }
                continue;
            }
            let path = scratch.0.join("threads").join(id.as_str());
            publish(&path.join("hub-source"), marker.as_bytes())?;
            host.store()
                .restore_from_staged_dir(id, &path)
                .map_err(|_| "cannot install Hub history")?;
        }
    }
    Ok(())
}
