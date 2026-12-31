//! A portable projection of conversations, rebuilt using the store's timestamped
//! import API. No source checkpoint, engine locator, tool or workspace is installed.
use super::*;
use crate::core::commands::engine_config;
use goat2_contracts::{
    BlobRef, ChatAttachment, Fold, FollowUpMode, InputId, LogEvent, LogLine, ModelSelection,
    RequestId, RequestKind, RuntimeMode, ThreadChanged, ThreadCreated, ThreadKind, TurnItemBody,
};
use goat2_host_ports::bot::hub_files::HUB_SOURCE_MARKER;
use goat2_host_ports::core::workspace_data::WorkspaceData as _;
use goat2_thread_store::{Store, StoreOptions};

pub(super) fn channel(id: &ThreadId) -> bool {
    // A v1 receiver would restore queued automation as a regular bot chat.
    !id.as_str().starts_with(AUTOMATION_THREAD_PREFIX)
        && goat2_host_channels::unified_runtime::is_unified_channel_thread(id.as_str())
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
    pub(super) lines: Vec<LogLine>,
    pending: Pending,
    // Stop and queue CAS are host sidecars, independent of the event fold.
    // Missing metadata must fail closed, even for an otherwise valid history.
    queue_held: bool,
    queue_revision: u64,
    /// The Google Workspace connectors whose data the chat holds. Absent when it holds none, so a
    /// Hub that cannot keep the mark refuses only a move that needs it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    workspace: Option<Vec<String>>,
}

#[derive(PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Pending {
    queue: Vec<InputId>,
    holds: Vec<(RequestId, Vec<InputId>)>,
    asks: Vec<RequestId>,
}

pub(super) fn pending(fold: &Fold) -> ResultOf<Pending> {
    // A provider switch already changed the card's model. Its handoff waits for
    // the next turn, possibly across restarts. Leave that intent on the source:
    // the receiver starts fresh with Chat.model and the projected conversation.
    if fold.active_run_id.is_some() || !fold.starting_input_ids.is_empty() {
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
            // Capture wrote it into the text ([write_quotes]).
            i.quoted_message = None;
        }
        // Keep the brief boundary without replaying a clear operation or
        // transferring a machine-specific actor identity.
        LogEvent::SessionCleared(clear) => clear.cleared_by = None,
        // Preserve branch topology while stripping machine-local native session refs so Hub
        // replicas rehydrate cleanly along the active branch without stale session ids.
        LogEvent::BranchSwitched(sw) => {
            sw.engine_ref = None;
            sw.restored_checkpoint_turn = None;
            sw.execution_mode = if sw.active_head_run_id.is_some() {
                goat2_contracts::BranchExecutionMode::ContextCarryover
            } else {
                goat2_contracts::BranchExecutionMode::FreshRoot
            };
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
            i.full_item = None;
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

type Quotes = BTreeMap<InputId, Box<goat2_contracts::QuotedMessage>>;

/// Writes the quotes taken from a copy's inputs into their text, also after an edit. An older
/// receiver refuses a manifest with a field it does not know, and clients draw this text as the
/// quote. A line that would grow past the log's limit keeps the person's words without it. Returns
/// the bytes added.
fn write_quotes(lines: &mut [LogLine], quotes: &Quotes) -> usize {
    let mut added = 0;
    for line in lines {
        let (id, text) = match &mut line.event {
            LogEvent::InputAccepted(i) => (&i.input_id, &mut i.text),
            LogEvent::InputChanged(c) => match &mut c.text {
                Some(text) => (&c.input_id, text),
                None => continue,
            },
            _ => continue,
        };
        let Some(quote) = quotes.get(id) else {
            continue;
        };
        let quoted = goat2_contracts::fallback_text(quote, text);
        let before = std::mem::replace(text, quoted);
        let grown = canonical(&line)
            .map(|bytes| bytes.len())
            .unwrap_or(usize::MAX);
        if grown > goat2_contracts::limits::BLOB_THRESHOLD_BYTES {
            match &mut line.event {
                LogEvent::InputAccepted(i) => i.text = before,
                LogEvent::InputChanged(c) => c.text = Some(before),
                _ => {}
            }
        } else {
            added += grown;
        }
    }
    added
}

fn attachments(event: &mut LogEvent) -> &mut [ChatAttachment] {
    attachment_list(event).map_or(&mut [], |list| list.as_mut_slice())
}

/// The attachment list of a replayable message, for leaving attachments out of a Hub copy.
pub(super) fn attachment_list(event: &mut LogEvent) -> Option<&mut Vec<ChatAttachment>> {
    match event {
        LogEvent::InputAccepted(i) => Some(&mut i.attachments),
        LogEvent::ItemCompleted(i) => match &mut i.item.body {
            TurnItemBody::UserMessage { attachments, .. }
            | TurnItemBody::AssistantMessage {
                attachments: Some(attachments),
                ..
            } => Some(attachments),
            _ => None,
        },
        _ => None,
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
    deferred: &mut attach::Deferred,
    remaining: &mut usize,
) -> ResultOf<Chat> {
    let queue_control = || {
        host.queue_control(id)
            .map_err(|_| "cannot read Hub queue state")
    };
    let (queue_held, queue_revision) = queue_control()?;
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
    let mut quotes = Quotes::new();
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
            if let LogEvent::InputAccepted(i) = &mut line.event
                && let Some(quote) = i.quoted_message.take()
            {
                quotes.insert(i.input_id.clone(), quote);
            }
            if !project(&mut line.event) {
                continue;
            }
            for a in attachments(&mut line.event) {
                let reference = a.blob.as_mut().ok_or("attachment bytes missing")?;
                // The bytes are read and checked after the rest of the copy is built (attach.rs).
                // A record whose size disagrees with its blob is left out there.
                deferred.defer(id, reference, a.size_bytes);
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
    *remaining = remaining
        .checked_sub(write_quotes(&mut lines, &quotes))
        .ok_or("Hub history exceeds budget")?;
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
        || queue_control()? != (queue_held, queue_revision)
    {
        return Err("Hub history changed".into());
    }
    // After the lines were read, so nothing in them can be newer than the mark.
    let workspace: Vec<String> = host
        .workspace_data_of(id)
        .map_err(|_| "cannot check Hub chat for Google Workspace data")?
        .into_iter()
        .collect();
    let workspace = (!workspace.is_empty()).then_some(workspace);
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
        queue_held,
        queue_revision,
        workspace,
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
    if chat.queue_revision > goat2_contracts::limits::MAX_SAFE_WIRE_INTEGER
        || (chat.queue_held && chat.queue_revision == 0)
    {
        return Err("invalid Hub queue revision".into());
    }
    if chat
        .model
        .options
        .iter()
        .flatten()
        .any(|o| o.is_persistence_option())
    {
        return Err("nonportable Hub model selection".into());
    }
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
        google_workspace_connectors: chat.workspace.clone(),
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
    if fold.pending_handoff.is_some() || pending(&fold)? != chat.pending {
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
        let mut queues = Vec::new();
        let mut installs = Vec::new();
        for chat in manifest.bots.values().flat_map(|member| &member.chats) {
            let source = &chat.id;
            let id = &map.threads[source];
            let marker = hash(&canonical(&(hash(receipt), source, id))?);
            let dest = threads.join(id.as_str());
            if let Some(card) = host.store().card(id) {
                directory(root, &dest, false)?;
                if read(&dest.join(HUB_SOURCE_MARKER), 128)?.as_deref() != Some(marker.as_bytes())
                    || card.kind != ThreadKind::Bot
                    || host
                        .queue_control(id)
                        .map_err(|_| "cannot read Hub queue state")?
                        != (chat.queue_held, chat.queue_revision)
                {
                    return Err("Hub thread identity conflict".into());
                }
                continue;
            }
            let path = scratch.0.join("threads").join(id.as_str());
            publish(&path.join(HUB_SOURCE_MARKER), marker.as_bytes())?;
            queues.push((id.clone(), chat.queue_held, chat.queue_revision));
            installs.push((id, path));
        }
        // Actors observe Stop at spawn and thaw ticks every unheld queue.
        // Install the durable controls before any imported card can appear.
        host.restore_queue_controls(&queues)
            .map_err(|_| "cannot restore Hub queue state")?;
        for (id, path) in installs {
            host.store()
                .restore_from_staged_dir(id, &path)
                .map_err(|_| "cannot install Hub history")?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A receiver from before quotes re-encodes the manifest and refuses an unknown field.
    #[test]
    fn a_copy_carries_quotes_in_the_text_and_never_as_a_field() {
        let quote: goat2_contracts::QuotedMessage =
            serde_json::from_value(serde_json::json!({ "excerpt": "one", "messageId": "m" }))
                .unwrap();
        let line = |seq: u64, event: serde_json::Value| {
            LogLine::new(
                seq,
                "2026-01-01T00:00:00Z",
                serde_json::from_value(event).unwrap(),
            )
        };
        let sent = |id: &str, text: &str| {
            serde_json::json!({ "type": "input.accepted", "inputId": id, "clientRequestId": id,
                "from": { "kind": "user" }, "mode": "followup", "text": text })
        };
        let full = "a".repeat(goat2_contracts::limits::BLOB_THRESHOLD_BYTES - 200);
        let mut lines = vec![
            line(2, sent("a", "why?")),
            line(
                3,
                serde_json::json!({ "type": "input.changed", "inputId": "a", "text": "how?" }),
            ),
            line(4, sent("b", "no quote")),
            line(5, sent("c", &full)),
        ];
        let long = goat2_contracts::QuotedMessage {
            excerpt: "b".repeat(600),
            ..quote.clone()
        };
        let quotes = Quotes::from([
            (InputId::new("a"), Box::new(quote.clone())),
            (InputId::new("c"), Box::new(long)),
        ]);
        assert!(write_quotes(&mut lines, &quotes) > 0);
        let text = |line: &LogLine| match &line.event {
            LogEvent::InputAccepted(i) => i.text.clone(),
            LogEvent::InputChanged(c) => c.text.clone().unwrap(),
            _ => unreachable!(),
        };
        assert_eq!(text(&lines[0]), "> one\n\nwhy?");
        assert_eq!(text(&lines[1]), "> one\n\nhow?");
        assert_eq!(text(&lines[2]), "no quote");
        // No room in the line: the person's words go without it.
        assert_eq!(text(&lines[3]), full);
        if let LogEvent::InputAccepted(input) = &mut lines[0].event {
            input.quoted_message = Some(Box::new(quote));
        }
        assert!(project(&mut lines[0].event));
        assert!(
            !serde_json::to_string(&lines)
                .unwrap()
                .contains("quotedMessage")
        );
    }
    use crate::core::{actor::Msg, test_hosts::make_host_with};
    use goat2_host_ports::core::queue_revision::{QueueHoldStore, check_queue_revision_cas};

    #[test]
    fn retry_after_hold_write_preserves_revision_and_rejects_conflicts() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path();
        let stopped = ThreadId::new("stopped");
        let resumed = ThreadId::new("resumed");
        let batch = [(stopped.clone(), true, 7), (resumed.clone(), false, 8)];
        let mut store = QueueHoldStore::default();
        let blocked = path.join("queue-revisions.json");
        std::fs::create_dir(&blocked).unwrap();
        assert!(store.restore_queues(path, &batch).is_err());
        std::fs::remove_dir(&blocked).unwrap();
        let mut recovered = QueueHoldStore::load(path);
        assert!(recovered.is_held(&stopped));
        recovered.restore_queues(path, &batch).unwrap();
        recovered.restore_queues(path, &batch).unwrap();
        assert!(
            recovered
                .restore_queues(path, &[(stopped.clone(), false, 7)])
                .is_err()
        );
        assert!(
            recovered
                .restore_queues(path, &[(resumed.clone(), false, 6)])
                .is_err()
        );
        let mut saved = QueueHoldStore::load(path);
        assert!(saved.is_held(&stopped));
        assert_eq!(saved.current_revision(&stopped, 0), 7);
        assert!(!saved.is_held(&resumed));
        assert_eq!(saved.current_revision(&resumed, 0), 8);
        assert_eq!(saved.set_held(path, &stopped, false, 0).unwrap(), (true, 8));
    }

    #[test]
    fn queue_metadata_is_required_even_with_intact_fold() {
        let mut chat = serde_json::json!({
            "id":"source", "at":"2026-12-14T00:00:00Z", "title":"Chat",
            "model":{"instanceId":"codex","model":"test"}, "mode":"full-access",
            "follow":"followup", "last":2, "lines":[],
            "pending":{"queue":["waiting"],"holds":[],"asks":[]}
        });
        assert!(serde_json::from_value::<Chat>(chat.clone()).is_err());
        chat["queue_held"] = true.into();
        assert!(serde_json::from_value::<Chat>(chat.clone()).is_err());
        chat["queue_revision"] = 7.into();
        let decoded: Chat = serde_json::from_value(chat.clone()).unwrap();
        assert_eq!(serde_json::to_value(decoded).unwrap(), chat);
    }

    #[tokio::test]
    async fn stop_and_queue_cas_survive_remap_and_restart() {
        let configure =
            |o: &mut crate::core::HostOptions| o.bot_runtime = Some(crate::BotService::FACTORY);
        let (a, _src, _) = make_host_with(configure, Default::default()).await;
        let (b, dst, _) = make_host_with(configure, Default::default()).await;
        let id = a.bot(&BotId::new("goat")).unwrap().session_thread_id;
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(a.send(
            &id,
            Msg::HoldQueue {
                held: true,
                expected_queue_revision: Some(0),
                reply: tx,
            }
        ));
        rx.await.unwrap().unwrap();
        let input = serde_json::from_value(serde_json::json!({
            "inputId":"waiting", "clientRequestId":"waiting", "from":{"kind":"user"},
            "mode":"followup", "text":"pending reply", "attachments":[]
        }))
        .unwrap();
        a.append(&id, vec![LogEvent::InputAccepted(input)]).unwrap();
        let before = a.queue_snapshot(&id).unwrap();
        assert!(before.held && before.queue_revision > 1);
        assert_eq!(before.queued_inputs.len(), 1);
        let roster = BTreeMap::from([("A/goat".to_owned(), "goat".to_owned())]);
        let bytes = export(&a, &roster).await.unwrap();
        let mapped = stage(&b, "stopped", &bytes).await.unwrap();
        let manifest = decode(&bytes).unwrap();
        let dest = manifest.mapping(&hash(b"stopped")).unwrap().threads[&id].clone();
        assert!(!b.is_queue_held(&dest));
        assert_eq!(b.queue_revision(&dest), 0);
        activate(&b, "stopped").await.unwrap();
        activate(&b, "stopped").await.unwrap();
        let moved = b
            .bot(&BotId::new(&mapped["A/goat"]))
            .unwrap()
            .session_thread_id;
        assert_ne!(id, moved);
        assert_eq!(moved, dest);
        let after = b.queue_snapshot(&moved).unwrap();
        assert_eq!(after.queued_inputs, before.queued_inputs);
        assert_eq!(
            (after.held, after.queue_revision),
            (true, before.queue_revision)
        );
        assert!(
            check_queue_revision_cas(after.queue_revision, Some(before.queue_revision - 1))
                .is_err()
        );
        assert!(
            check_queue_revision_cas(after.queue_revision, Some(before.queue_revision)).is_ok()
        );
        let (tx, rx) = tokio::sync::oneshot::channel();
        assert!(b.send(
            &moved,
            Msg::HoldQueue {
                held: false,
                expected_queue_revision: Some(before.queue_revision - 1),
                reply: tx,
            }
        ));
        assert_eq!(
            rx.await.unwrap().unwrap_err().code,
            crate::api::Reason::QueueRevisionMismatch
        );
        assert_eq!(b.queue_snapshot(&moved).unwrap(), after);
        a.shutdown().await;
        b.shutdown().await;
        let persisted = QueueHoldStore::load(dst.path());
        assert!(persisted.is_held(&moved));
        assert_eq!(persisted.current_revision(&moved, 0), before.queue_revision);
    }

    #[test]
    fn project_strips_native_refs_and_checkpoints_from_branch_switched() {
        let mut ev = LogEvent::BranchSwitched(Box::new(goat2_contracts::BranchSwitched {
            active_head_run_id: Some(goat2_contracts::RunId::new("r1")),
            previous_head_run_id: Some(goat2_contracts::RunId::new("r2")),
            rewound_before_run_id: Some(goat2_contracts::RunId::new("r2")),
            execution_mode: goat2_contracts::BranchExecutionMode::NativeFork,
            engine_ref: Some(goat2_contracts::EngineRef {
                driver: goat2_contracts::EngineDriver::Codex,
                id: "secret-native-thread".into(),
            }),
            restored_checkpoint_turn: Some(1),
        }));
        assert!(project(&mut ev));
        let LogEvent::BranchSwitched(bs) = ev else {
            panic!("expected BranchSwitched");
        };
        assert_eq!(
            bs.execution_mode,
            goat2_contracts::BranchExecutionMode::ContextCarryover
        );
        assert_eq!(bs.engine_ref, None);
        assert_eq!(bs.restored_checkpoint_turn, None);

        let mut root_ev = LogEvent::BranchSwitched(Box::new(goat2_contracts::BranchSwitched {
            active_head_run_id: None,
            previous_head_run_id: Some(goat2_contracts::RunId::new("r1")),
            rewound_before_run_id: Some(goat2_contracts::RunId::new("r1")),
            execution_mode: goat2_contracts::BranchExecutionMode::NativeResume,
            engine_ref: None,
            restored_checkpoint_turn: Some(0),
        }));
        assert!(project(&mut root_ev));
        let LogEvent::BranchSwitched(rbs) = root_ev else {
            panic!("expected BranchSwitched");
        };
        assert_eq!(
            rbs.execution_mode,
            goat2_contracts::BranchExecutionMode::FreshRoot
        );
        assert_eq!(rbs.restored_checkpoint_turn, None);
    }
}
