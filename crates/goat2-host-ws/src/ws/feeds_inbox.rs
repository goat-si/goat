//! The settings, usage and inbox feeds, with the inbox wire cache and the remote inbox merge.

use super::*;

static SETTINGS_WIRE: std::sync::LazyLock<
    LatestShared<(
        goat2_contracts::HostSettings,
        Option<goat2_contracts::HostSettingsReadIssue>,
    )>,
> = std::sync::LazyLock::new(LatestShared::default);

static USAGE_WIRE: std::sync::LazyLock<LatestShared<goat2_contracts::UsageLedgerSnapshot>> =
    std::sync::LazyLock::new(LatestShared::default);

/// subscribe_settings: the whole settings at once and after every change (docs/structure/71 I-2).
/// `read_issue`: what of this host's settings file was not read (#5720); fixed until the host starts again.
pub(super) async fn settings_feed(
    mut rx: tokio::sync::watch::Receiver<goat2_contracts::HostSettings>,
    tx: Tx,
    sub_id: String,
    read_issue: Option<goat2_contracts::HostSettingsReadIssue>,
) {
    loop {
        let mut settings = rx.borrow_and_update().clone();
        settings.pull_request_watch_policy_supported = true;
        let key = (settings, read_issue.clone());
        let shared = SETTINGS_WIRE.get_or_build(
            &key,
            || key.clone(),
            || {
                SharedFrame::new(&HostFrame::Settings {
                    sub_id: String::new(),
                    machine: None,
                    settings: key.0.clone(),
                    external_mcp_injection_enabled: Some(true),
                    settings_read_issue: key.1.clone(),
                })
            },
        );
        match shared {
            Some(frame) => send_shared(&tx, &sub_id, &frame),
            None => send(
                &tx,
                HostFrame::Settings {
                    sub_id: sub_id.clone(),
                    machine: None,
                    settings: key.0,
                    external_mcp_injection_enabled: Some(true),
                    settings_read_issue: key.1,
                },
            ),
        }
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// subscribe_usage: sends the current cached usage snapshot immediately and subsequent changes.
pub(super) async fn usage_feed(
    mut rx: tokio::sync::watch::Receiver<goat2_contracts::UsageLedgerSnapshot>,
    tx: Tx,
    sub_id: String,
    policy: Arc<push::PushPolicy>,
) {
    loop {
        let shared = {
            let borrowed = rx.borrow_and_update();
            USAGE_WIRE.get_or_build(
                &*borrowed,
                || borrowed.clone(),
                || {
                    SharedFrame::new(&HostFrame::Usage {
                        sub_id: String::new(),
                        snapshot: Box::new(borrowed.clone()),
                    })
                },
            )
        };
        match shared {
            Some(frame) => send_shared(&tx, &sub_id, &frame),
            None => {
                let snapshot = rx.borrow().clone();
                send(
                    &tx,
                    HostFrame::Usage {
                        sub_id: sub_id.clone(),
                        snapshot: Box::new(snapshot),
                    },
                );
            }
        }
        policy.pace().await;
        if rx.changed().await.is_err() {
            return;
        }
    }
}

/// Largest inbox frame sent whole: the largest WebSocket message a client of this host is held to.
pub(super) const INBOX_FRAME_MAX_BYTES: usize = limits::WS_MAX_CLIENT_MESSAGE_BYTES;

/// The wire form of one published inbox snapshot: the `items` JSON of the whole list and,
/// built the first time an `acceptParts` subscription needs them, of each C5-20 part. Built once
/// per snapshot ([InboxWires]) and shared by every subscription of every connection, whose queued
/// frames hold it ([Outgoing::Inbox]) until they are written.
pub(super) struct InboxWire {
    pub(super) whole: Arc<str>,
    /// None: an item failed to serialize (logged once).
    pub(super) parts: std::sync::OnceLock<Option<Vec<Arc<str>>>>,
}

impl InboxWire {
    /// The `items` JSON of each part of at most [limits::INBOX_PART_MAX_BYTES] (C5-20).
    pub(super) fn parts(&self, items: &[goat2_contracts::DecisionItem]) -> Option<&[Arc<str>]> {
        self.parts
            .get_or_init(
                || match split_inbox_parts(items, limits::INBOX_PART_MAX_BYTES) {
                    Ok(parts) => Some(parts),
                    Err(_) => {
                        tracing::error!(target: "goat2_host_ws::ws", "an inbox frame failed to split and was not sent");
                        None
                    }
                },
            )
            .as_deref()
    }
}

/// The wire form of each inbox snapshot ([InboxWire]), found here by the subscriptions sending
/// it. The cache holds it weakly: each subscription holds the wire of the list it last sent, so a
/// snapshot's JSON is freed once no subscription holds it (all moved on, or ended), and frames
/// already queued keep their own share of it. An entry whose snapshot or wire is gone is dropped
/// at the next lookup.
#[derive(Default)]
pub(super) struct InboxWires {
    pub(super) wires: std::sync::Mutex<Vec<(InboxSnapshot, std::sync::Weak<InboxWireCell>)>>,
    /// Snapshots serialized so far (a test probe).
    pub(super) built: AtomicU64,
}

impl InboxWires {
    /// The wire form of `items`, serialized by the first subscription that asks for it; the
    /// others wait for it and share it. None: the list failed to serialize (logged once).
    pub(super) fn wire(
        &self,
        items: &crate::core::inbox_feed::InboxItems,
    ) -> Option<Arc<InboxWireCell>> {
        let cell = {
            let mut wires = self.wires.lock().unwrap_or_else(|p| p.into_inner());
            // A snapshot nobody holds any more is never asked for again: its allocation stays
            // while a Weak points at it, so its address is not reused by a live one meanwhile.
            wires.retain(|(snapshot, cell)| snapshot.strong_count() > 0 && cell.strong_count() > 0);
            let held = wires
                .iter()
                .find(|(snapshot, _)| std::ptr::eq(snapshot.as_ptr(), Arc::as_ptr(items)))
                .and_then(|(_, cell)| cell.upgrade());
            match held {
                Some(cell) => cell,
                None => {
                    let cell: Arc<InboxWireCell> = Arc::default();
                    wires.push((Arc::downgrade(items), Arc::downgrade(&cell)));
                    cell
                }
            }
        };
        cell.get_or_init(|| {
            self.built.fetch_add(1, Ordering::SeqCst);
            match serde_json::to_string(&items.items) {
                Ok(whole) => Some(InboxWire {
                    whole: whole.into(),
                    parts: std::sync::OnceLock::new(),
                }),
                Err(_) => {
                    tracing::error!(target: "goat2_host_ws::ws", "an inbox frame failed to serialize and was not sent");
                    None
                }
            }
        });
        cell.get().is_some_and(Option::is_some).then_some(cell)
    }
}

pub(super) type InboxWireCell = std::sync::OnceLock<Option<InboxWire>>;
/// A snapshot [InboxWires] keeps a wire for, without keeping the snapshot itself.
pub(super) type InboxSnapshot = std::sync::Weak<crate::core::inbox_feed::InboxList>;

/// The `items` JSON of non-empty consecutive runs of `items` of at most `max_items_bytes`
/// each (C5-20). Never cuts an item: one whose JSON alone is over `max_items_bytes` travels
/// alone. An empty list is one empty part.
pub(super) fn split_inbox_parts(
    items: &[goat2_contracts::DecisionItem],
    max_items_bytes: usize,
) -> Result<Vec<Arc<str>>, serde_json::Error> {
    let mut parts = Vec::new();
    let mut current = String::from("[");
    for item in items {
        let item = serde_json::to_string(item)?;
        // The run's items, the comma before this one and the closing bracket.
        if current.len() > 1 && current.len() + 1 + item.len() + 1 > max_items_bytes {
            current.push(']');
            parts.push(Arc::from(std::mem::replace(
                &mut current,
                String::from("["),
            )));
        }
        if current.len() > 1 {
            current.push(',');
        }
        current.push_str(&item);
    }
    current.push(']');
    parts.push(Arc::from(current));
    Ok(parts)
}

/// An `inbox` frame for `sub_id` whose `items` are the shared JSON `items` ([Outgoing::Inbox]):
/// the frame serialized with no items, cut around its empty `items` array. That key appears
/// once: inside the JSON string of an id every quote is escaped.
pub(super) fn inbox_frame(
    sub_id: &str,
    part: Option<goat2_contracts::InboxPart>,
    unreadable: Option<goat2_contracts::InboxUnreadable>,
    items: &Arc<str>,
) -> Option<Outgoing> {
    const EMPTY_ITEMS: &str = "\"items\":[]";
    let empty = serde_json::to_string(&HostFrame::Inbox {
        sub_id: sub_id.to_owned(),
        items: Vec::new(),
        part,
        unreadable,
    })
    .ok()?;
    let at = empty.find(EMPTY_ITEMS)?;
    let key = EMPTY_ITEMS.len() - 2;
    Some(Outgoing {
        body: Body::Inbox {
            head: empty[..at + key].to_owned(),
            items: Arc::clone(items),
            tail: empty[at + EMPTY_ITEMS.len()..].to_owned(),
        },
        live: None,
    })
}

/// Merges the local inbox snapshot with live remote peer items from `remote_cards`
/// ([goat2_host_ports::bot::decisions::remote_inbox_items]). Preserves the
/// original `Arc` (and `InboxWires` zero-copy wire cache) when no remote peer items exist.
pub(super) fn merge_inbox_with_remote(
    local: &crate::core::inbox_feed::InboxItems,
    remote_cards: Option<&Arc<RemoteCards>>,
) -> crate::core::inbox_feed::InboxItems {
    let Some(hub) = remote_cards else {
        return local.clone();
    };
    let remote = goat2_host_ports::bot::decisions::remote_inbox_items(hub);
    if remote.is_empty() && local.items.iter().all(|item| item.machine.is_none()) {
        return local.clone();
    }
    let mut items: Vec<goat2_contracts::DecisionItem> = local
        .items
        .iter()
        .filter(|item| item.machine.is_none())
        .cloned()
        .collect();
    items.extend(remote);
    items.sort_by(|a, b| b.created_at.cmp(&a.created_at).then(a.id.cmp(&b.id)));
    Arc::new(crate::core::inbox_feed::InboxList {
        items,
        unreadable: local.unreadable.clone(),
    })
}

#[cfg(test)]
pub(super) async fn inbox(
    rx: tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>,
    tx: Tx,
    sub_id: String,
    accept_parts: bool,
    wires: Arc<InboxWires>,
) {
    inbox_with_remote(rx, None, tx, sub_id, accept_parts, wires).await;
}

/// `subscribe_inbox` (docs/structure/71 I-1, v1 DecisionFeed; C5-20 `acceptParts`): every open item at
/// once, then the whole list again after each change the host publishes ([crate::core::inbox_feed]).
///
/// Without `accept_parts`: each frame is the whole list; a list larger than
/// [INBOX_FRAME_MAX_BYTES] is refused once with `not_available` until a list fits again.
/// With `accept_parts`: lists larger than [limits::INBOX_PART_MAX_BYTES] are split back-to-back
/// into `inbox` frames carrying `part: { snapshotId, index, last }` bounded at
/// [limits::INBOX_PART_MAX_BYTES] bytes of `items` JSON per part (single oversized items travel
/// alone without being cut). A part over [limits::HOST_FRAME_MAX_BYTES] (C5-28 rule 4) is never
/// sent: the parts before it go out, then the `payload_too_large` error frame for this `subId`
/// ([over_cap_refusal]), and the subscription ends (no later part, no later list); the client
/// subscribes again with a new `subId`.
///
/// Memory: the list's JSON is built once per snapshot for every subscription ([InboxWires]), and
/// each queued frame shares it ([Outgoing::Inbox]): many subscriptions to a large inbox hold one
/// copy of it, not one each.
pub(super) async fn inbox_with_remote(
    mut rx: tokio::sync::watch::Receiver<crate::core::inbox_feed::InboxState>,
    remote_cards: Option<Arc<RemoteCards>>,
    tx: Tx,
    sub_id: String,
    accept_parts: bool,
    wires: Arc<InboxWires>,
) {
    let full = tx.unbounded();
    // Watch remote inbox changes BEFORE reading the initial snapshot so no peer change is missed
    // between initial merge and the select loop. Using a dedicated watch channel (instead of the
    // full RemoteEvent broadcast) prevents lag drops under 100-machine bursts and avoids waking on
    // non-inbox card churn.
    let mut remote_rx = remote_cards.as_ref().map(|hub| hub.watch_inbox());
    let mut last: Option<crate::core::inbox_feed::InboxItems> = None;
    // The wire form of `last`, held (never read) so other subscriptions sending it share it
    // ([InboxWires]).
    let mut _last_wire: Option<Arc<InboxWireCell>> = None;
    let mut snapshot_seq: u64 = 0;
    // The client was told the current list is too large (until one fits); the host logged it.
    let (mut refused, mut warned) = (false, false);
    // The client was told the inbox cannot be read (until a list is read again, C5-30).
    let mut unreadable = false;
    loop {
        if !tx.has_burst_room() {
            tx.wait_drained().await;
        }
        let state = rx.borrow_and_update().clone();
        let local_items = match state {
            Ok(items) => {
                unreadable = false;
                items
            }
            // Once per failure: the subscription stays open, the client keeps the list it has,
            // and the next list read goes out as usual.
            Err(err) => {
                if !unreadable {
                    error(
                        &full,
                        Some(sub_id.clone()),
                        None,
                        "store_error",
                        err.to_string(),
                    );
                    unreadable = true;
                }
                // The next list read goes out even when it equals the one sent before the
                // failure: it tells the client the inbox is current again (C5-30).
                last = None;
                _last_wire = None;
                if rx.changed().await.is_err() {
                    return;
                }
                continue;
            }
        };
        if let Some(remote) = remote_rx.as_mut() {
            let _ = *remote.borrow_and_update();
        }
        let items = merge_inbox_with_remote(&local_items, remote_cards.as_ref());
        if last
            .as_ref()
            .is_none_or(|sent| !Arc::ptr_eq(sent, &items) && **sent != *items)
        {
            let wire_cell = wires.wire(&items);
            let wire = wire_cell
                .as_ref()
                .and_then(|cell| cell.get())
                .and_then(Option::as_ref);
            let single_limit = if accept_parts {
                limits::INBOX_PART_MAX_BYTES
            } else {
                INBOX_FRAME_MAX_BYTES
            };
            match wire.and_then(|wire| {
                let frame = inbox_frame(&sub_id, None, items.unreadable.clone(), &wire.whole)?;
                Some((wire, frame))
            }) {
                Some((wire, frame)) if frame.len() > single_limit && accept_parts => {
                    if let Some(parts) = wire.parts(items.as_ref()) {
                        snapshot_seq += 1;
                        let snapshot_id = format!("s-{snapshot_seq}");
                        let total = parts.len();
                        let mut frames = Vec::with_capacity(total);
                        // C5-28 rule 4: the first part over the cap ends this snapshot.
                        let mut over_cap: Option<usize> = None;
                        let mut ok = true;
                        for (idx, part) in parts.iter().enumerate() {
                            let last = idx + 1 == total;
                            let meta = goat2_contracts::InboxPart {
                                snapshot_id: snapshot_id.clone(),
                                index: u32::try_from(idx).unwrap_or(u32::MAX),
                                last,
                            };
                            // C5-31: the unreadable threads ride on the last part only.
                            let unreadable = last.then(|| items.unreadable.clone()).flatten();
                            match inbox_frame(&sub_id, Some(meta), unreadable, part) {
                                Some(frame) if frame.len() > limits::HOST_FRAME_MAX_BYTES => {
                                    over_cap = Some(frame.len());
                                    break;
                                }
                                Some(frame) => frames.push(frame),
                                None => {
                                    tracing::error!(
                                        target: "goat2_host_ws::ws",
                                        "a chunked inbox frame failed to serialize and was not sent"
                                    );
                                    ok = false;
                                    break;
                                }
                            }
                        }
                        if ok {
                            for frame in frames {
                                enqueue(&full, frame);
                            }
                            if let Some(bytes) = over_cap {
                                send(
                                    &full,
                                    over_cap_refusal(
                                        Some("inbox"),
                                        bytes,
                                        Some(sub_id.clone()),
                                        None,
                                    ),
                                );
                                tx.burst_done();
                                return;
                            }
                            tx.burst_done();
                            refused = false;
                        }
                    }
                }
                Some((_, frame)) if frame.len() > INBOX_FRAME_MAX_BYTES => {
                    if !warned {
                        tracing::warn!(
                            target: "goat2_host_ws::ws",
                            items = items.len(),
                            bytes = frame.len(),
                            "an inbox frame is larger than a WebSocket message; not sent"
                        );
                        warned = true;
                    }
                    if !refused {
                        error(
                            &full,
                            Some(sub_id.clone()),
                            None,
                            "not_available",
                            "the inbox is too large to send in one frame",
                        );
                        refused = true;
                    }
                }
                Some((_, frame)) => {
                    enqueue(&full, frame);
                    tx.burst_done();
                    refused = false;
                }
                None => {
                    tracing::error!(target: "goat2_host_ws::ws", "an inbox frame failed to serialize and was not sent")
                }
            }
            last = Some(items);
            _last_wire = wire_cell;
        }
        match remote_rx.as_mut() {
            Some(remote) => {
                tokio::select! {
                    changed = rx.changed() => {
                        if changed.is_err() {
                            return;
                        }
                    }
                    changed = remote.changed() => {
                        if changed.is_err() {
                            remote_rx = None;
                        }
                    }
                }
            }
            None => {
                if rx.changed().await.is_err() {
                    return;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_contracts::{Epoch, MachineRef, NeedsYou, RequestKind, ThreadCard, ThreadId};
    use std::num::NonZeroUsize;

    const CARD_JSON: &str =
        include_str!("../../../goat2-contracts/tests/fixtures/thread_card/example.json");

    fn remote_card(id: &str, seq: u64, at: &str) -> ThreadCard {
        let mut c: ThreadCard = serde_json::from_str(CARD_JSON).unwrap();
        c.id = ThreadId::new(id);
        c.title = format!("Title {id}");
        c.card_seq = seq;
        c.updated_at = at.into();
        c.status = goat2_contracts::ThreadStatus::NeedsYou;
        c.needs_you = Some(NeedsYou {
            kind: RequestKind::Approval,
            summary: format!("Approve {id}"),
            request_id: None,
        });
        c.needs_you_at = Some(at.into());
        c.open_asks = 1;
        c
    }

    fn peer(node: &str) -> MachineRef {
        MachineRef {
            node_id: node.into(),
            name: node.into(),
        }
    }

    fn decode_inbox(out: &Outgoing) -> serde_json::Value {
        let Body::Inbox { head, items, tail } = &out.body else {
            panic!("expected inbox body");
        };
        serde_json::from_str(&format!("{head}{items}{tail}")).unwrap()
    }

    #[tokio::test]
    async fn inbox_feed_retains_remote_items_across_unlinked_detached_and_reattaching_peers() {
        let hub = RemoteCards::new(NonZeroUsize::new(10).unwrap());
        let (_local_tx, local_rx) =
            tokio::sync::watch::channel(Ok(Arc::new(crate::core::inbox_feed::InboxList {
                items: Vec::new(),
                unreadable: None,
            })));
        let (out_tx, mut out_rx) = mpsc::unbounded_channel();
        let tx = Tx::new(out_tx, 1024 * 1024).for_subscription();
        let task = tokio::spawn(inbox_with_remote(
            local_rx,
            Some(hub.clone()),
            tx,
            "sub-1".into(),
            false,
            Arc::default(),
        ));

        // Initial empty inbox frame.
        let initial = decode_inbox(&out_rx.recv().await.unwrap());
        assert_eq!(initial["items"].as_array().unwrap().len(), 0);

        // 1. Unlinked peer publishes a Plane-1 live-head needs_you -> appears immediately.
        hub.set_unlinked_inbox(
            peer("unlinked-a"),
            vec![Arc::new(remote_card("thr-u1", 0, "2026-12-29T00:01:00Z"))],
            0,
        );
        let frame1 = decode_inbox(&out_rx.recv().await.unwrap());
        let items1 = frame1["items"].as_array().unwrap();
        assert_eq!(items1.len(), 1, "{frame1}");
        assert_eq!(items1[0]["machine"]["nodeId"], "unlinked-a");

        // 2. Linked peer with needs_you is policy-detached and then re-attached -> ZERO vanish!
        let mut feed_b = hub.attach(peer("linked-b")).unwrap();
        feed_b.apply(|p| {
            let mut out = p.changed(remote_card("thr-b1", 1, "2026-12-29T00:02:00Z"));
            out.extend(p.caught_up(Epoch::new("ep-b"), 1));
            (out, ())
        });
        let frame2 = decode_inbox(&out_rx.recv().await.unwrap());
        assert_eq!(frame2["items"].as_array().unwrap().len(), 2, "{frame2}");

        assert!(hub.detach("linked-b"));
        let _reattached_b = hub.attach(peer("linked-b")).unwrap();
        // Neither detach nor reattach may emit a frame dropping linked-b's inbox item.
        assert!(
            tokio::time::timeout(std::time::Duration::from_millis(40), out_rx.recv())
                .await
                .is_err(),
            "detach/reattach must not emit a vanish frame"
        );

        // 3. Clearing unlinked peer (e.g. offline/unreachable) removes only unlinked-a.
        hub.clear_unlinked_inbox("unlinked-a");
        let frame3 = decode_inbox(&out_rx.recv().await.unwrap());
        let items3 = frame3["items"].as_array().unwrap();
        assert_eq!(items3.len(), 1, "{frame3}");
        assert_eq!(items3[0]["machine"]["nodeId"], "linked-b");

        task.abort();
    }
}
