//! Live thread stream and running-item broadcast layer for [Host].

use super::*;
use goat2_contracts::PromptSuggestion;

fn send_live_text(
    tx: &broadcast::Sender<ThreadLive>,
    item_id: ItemId,
    stream: u64,
    stream_kind: ContentStreamKind,
    emitted: Option<(u64, String)>,
) {
    if let Some((offset, text)) = emitted {
        let _ = tx.send(ThreadLive::Text {
            item_id,
            stream,
            offset,
            stream_kind,
            text,
        });
    }
}

fn flush_stream_tail(tx: &broadcast::Sender<ThreadLive>, stream: &mut StreamingText) {
    let tail = stream.gate_emit(None).filter(|_| !stream.hidden);
    send_live_text(tx, stream.item_id.clone(), stream.stream, stream.kind, tail);
}

fn store_and_broadcast_running_item(entry: &mut LiveThread, item: Box<goat2_contracts::TurnItem>) {
    let item: Arc<goat2_contracts::TurnItem> = Arc::from(item);
    entry
        .running_items
        .insert(item.id.clone(), Arc::clone(&item));
    let _ = entry.tx.send(ThreadLive::ItemStarted(item));
}

impl Host {
    fn prepare_running_item(&self, item: &mut goat2_contracts::TurnItem) {
        actor::redact_approval_item(self, item);
        goat2_host_kit::genui_sanitize::sanitize_turn_item(item);
    }

    /// Keep a bounded snapshot for late subscribers and broadcast without copying the item.
    pub(crate) fn item_started(&self, id: &ThreadId, mut item: Box<goat2_contracts::TurnItem>) {
        const MAX_RUNNING_ITEMS: usize = 4096;
        let _publication = self.inner.secrets.approval_values().publication();
        self.prepare_running_item(&mut item);
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if entry.running_items.len() >= MAX_RUNNING_ITEMS
            && !entry.running_items.contains_key(&item.id)
        {
            tracing::warn!(target: "goat2_host_core::core", thread = %id, "running item limit reached");
            return;
        }
        store_and_broadcast_running_item(entry, item);
    }

    /// Atomically update and rebroadcast the single best-matching currently running `goat_run` row
    /// for `(thread_id, run_id)` under the `live` lock so a completed or ended item can never be
    /// reinserted as running.
    pub fn rebroadcast_code_run_progress(
        &self,
        thread_id: &ThreadId,
        run_id: &RunId,
        snapshot: &crate::mcp::cell_recover::CodeRunSnapshot,
    ) {
        let _publication = self.inner.secrets.approval_values().publication();
        let mut live = self.live_threads();
        let Some(entry) = live.get_mut(thread_id) else {
            return;
        };
        let mut candidates: Vec<(&ItemId, &Arc<goat2_contracts::TurnItem>)> = entry
            .running_items
            .iter()
            .filter(|(_, item)| {
                item.run_id.as_ref() == Some(run_id)
                    && matches!(
                        &item.body,
                        goat2_contracts::TurnItemBody::DynamicTool {
                            tool_name,
                            input,
                            ..
                        } if goat2_contracts::is_code_run_tool_call(
                            tool_name.as_deref(),
                            input,
                        )
                    )
            })
            .collect();
        if candidates.is_empty() {
            return;
        }
        // Prefer an exact title match when multiple goat_run calls overlap; otherwise pick the
        // earliest started running item deterministically.
        candidates.sort_by(|(_, a), (_, b)| {
            let a_exact = snapshot.title.is_some() && a.title == snapshot.title;
            let b_exact = snapshot.title.is_some() && b.title == snapshot.title;
            b_exact
                .cmp(&a_exact)
                .then_with(|| a.ordinal.cmp(&b.ordinal))
                .then_with(|| a.started_at.cmp(&b.started_at))
                .then_with(|| a.id.as_str().cmp(b.id.as_str()))
        });
        let mut updated = (**candidates[0].1).clone();
        crate::mcp::cell_recover::apply_code_run_snapshot(&mut updated, snapshot, true);
        self.prepare_running_item(&mut updated);
        store_and_broadcast_running_item(entry, Box::new(updated));
    }

    /// Streaming text for an unfinished item (never stored).
    pub fn stream_text(
        &self,
        id: &ThreadId,
        item_id: &ItemId,
        kind: ContentStreamKind,
        text: &str,
    ) {
        let started = {
            let live = self.live_threads();
            live.get(id)
                .is_some_and(|entry| entry.streaming.iter().any(|s| &s.item_id == item_id))
        };
        // Only this thread's actor streams its items, so the item is still new below. Read before
        // the live lock: the card takes the store's lock.
        let start = (!started).then(|| {
            let after_seq = self.inner.store.card(id).map_or(0, |card| card.applied_seq);
            let hidden = kind == ContentStreamKind::AssistantText
                && self.runtime_of(id).is_some_and(|rt| {
                    rt.kind == Some(ThreadKind::Bot)
                        && rt.active_run.is_some()
                        && !rt.run_has_person
                });
            (after_seq, crate::util::now_rfc3339(), hidden)
        });
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if entry.ended.contains(item_id) {
            tracing::debug!(target: "goat2_host_core::core", thread = %id, item = %item_id, "delta after the item's stream ended: dropped");
            return;
        }
        let (stream_id, emitted, stream_kind, new_tail, hidden) =
            match entry.streaming.iter_mut().find(|s| &s.item_id == item_id) {
                Some(stream) => {
                    if stream.kind != kind {
                        tracing::debug!(
                            target: "goat2_host_core::core",
                            ?item_id,
                            first_kind = ?stream.kind,
                            ?kind,
                            "stream kind changed; retaining first kind"
                        );
                    }
                    let had_tail = stream.holds_command_tail();
                    let emitted = stream.gate_emit(Some(text));
                    (
                        stream.stream,
                        emitted,
                        stream.kind,
                        !had_tail && stream.holds_command_tail(),
                        stream.hidden,
                    )
                }
                None => {
                    let (after_seq, at, hidden) = start.unwrap_or_default();
                    let stream_id = STREAM_IDS.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let mut stream = StreamingText {
                        item_id: item_id.clone(),
                        stream: stream_id,
                        kind,
                        text: String::new(),
                        units: 0,
                        base: 0,
                        written: 0,
                        after_seq,
                        at,
                        secret_tail: Default::default(),
                        genui_gate: goat2_host_kit::genui_sanitize::GenUiStreamGate::for_kind(kind),
                        hidden,
                    };
                    let emitted = stream.gate_emit(Some(text));
                    let new_tail = stream.holds_command_tail();
                    entry.streaming.push(stream);
                    (stream_id, emitted, kind, new_tail, hidden)
                }
            };
        if new_tail {
            bound_command_tails(&mut live);
        }
        if hidden {
            return;
        }
        let entry = live.get_mut(id).expect("inserted above");
        send_live_text(&entry.tx, item_id.clone(), stream_id, stream_kind, emitted);
    }

    /// The engine said this message is a working note. In a bot chat none of its live text is sent
    /// (true); other threads show it.
    pub(crate) fn mute_working_note(&self, id: &ThreadId, item_id: &ItemId) -> bool {
        let muted = self.is_bot_conversation(id);
        if muted {
            let mut live = self.live_threads();
            let entry = live.entry(id.clone()).or_insert_with(new_live);
            entry.ended.insert(item_id.clone());
        }
        muted
    }

    pub(crate) fn usage_update(
        &self,
        id: &ThreadId,
        usage: goat2_contracts::ThreadTokenUsageSnapshot,
    ) {
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        let _ = entry.tx.send(ThreadLive::Usage {
            usage: Box::new(usage),
            updated_at: crate::util::now_rfc3339(),
        });
    }

    /// Tells the thread's live subscribers its next-prompt suggestion changed (None clears it).
    /// A subscriber that joins later reads the current one.
    pub(crate) fn prompt_suggestion_update(&self, id: &ThreadId, s: Option<PromptSuggestion>) {
        if let Some(entry) = self.live_threads().get_mut(id) {
            let _ = entry.tx.send(ThreadLive::PromptSuggestion(s.map(Box::new)));
        }
    }

    #[track_caller]
    pub(super) fn live_threads(&self) -> std::sync::MutexGuard<'_, HashMap<ThreadId, LiveThread>> {
        self.inner.live.lock().expect("live")
    }

    /// An item of the thread is streaming text now.
    pub fn is_streaming(&self, id: &ThreadId) -> bool {
        self.live_threads()
            .get(id)
            .is_some_and(|l| !l.streaming.is_empty())
    }

    /// The item's stream ended: it leaves the live set (call it BEFORE appending the item's
    /// item.completed, see [StreamingText]) and later deltas of the item in this run are dropped.
    pub fn stream_done(&self, id: &ThreadId, item_id: &ItemId) {
        let mut live = self.live_threads();
        // Recorded even when the thread has no live entry yet (no subscriber, no delta so far):
        // a trailing delta must not start the item's stream after its item.completed.
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        if let Some(pos) = entry.streaming.iter().position(|s| &s.item_id == item_id) {
            let mut s = entry.streaming.remove(pos);
            flush_stream_tail(&entry.tx, &mut s);
        }
        entry.ended.insert(item_id.clone());
        let _ = entry.tx.send(ThreadLive::TextDone {
            item_id: item_id.clone(),
        });
    }

    /// One running item of the thread (live, [Self::item_started]), e.g. the question a request
    /// inside a run refers to.
    pub fn running_item(
        &self,
        id: &ThreadId,
        item_id: &ItemId,
    ) -> Option<Arc<goat2_contracts::TurnItem>> {
        self.live_threads()
            .get(id)
            .and_then(|entry| entry.running_items.get(item_id).cloned())
    }

    /// Whether a tool or other item of the thread is running (live, [Self::item_started]).
    pub(crate) fn is_item_running(&self, id: &ThreadId, item: &ItemId) -> bool {
        self.live_threads()
            .get(id)
            .is_some_and(|entry| entry.running_items.contains_key(item))
    }

    pub(crate) fn has_running_items(&self, id: &ThreadId) -> bool {
        self.live_threads().get(id).is_some_and(|entry| {
            entry
                .running_items
                .values()
                .any(|item| !matches!(item.body, goat2_contracts::TurnItemBody::Error { .. }))
        })
    }

    pub(crate) fn running_items_clear(&self, id: &ThreadId) {
        self.running_items_end(id, &[]);
    }

    /// The running items of the thread ended, except `keep`: rows of native work that outlived its
    /// turn, which no later run's end concerns.
    pub(crate) fn running_items_end(&self, id: &ThreadId, keep: &[ItemId]) {
        if let Some(entry) = self.live_threads().get_mut(id) {
            entry.keep_running_items(keep);
        }
    }

    /// Every stream of the thread ended and nothing of it runs any more.
    pub(crate) fn stream_clear(&self, id: &ThreadId) {
        self.stream_end(id, &[]);
    }

    /// [Self::stream_clear] that leaves the rows of `keep` running ([Self::running_items_end]).
    pub(crate) fn stream_end(&self, id: &ThreadId, keep: &[ItemId]) {
        let mut live = self.live_threads();
        if let Some(entry) = live.get_mut(id) {
            // Fresh tables: cleared ones keep their allocation while the entry idles.
            entry.keep_running_items(keep);
            entry.ended = HashSet::new();
            for mut s in std::mem::take(&mut entry.streaming) {
                flush_stream_tail(&entry.tx, &mut s);
                let _ = entry.tx.send(ThreadLive::TextDone { item_id: s.item_id });
            }
        }
        // The run's end is when an unwatched thread's entry turns idle.
        live_residency::enforce(&mut live, self.inner.opts.live_idle_budget_bytes);
    }

    /// [crate::api::WsHost::live_streams]: a lookup under the live lock, nothing cloned.
    pub fn live_streams(&self, id: &ThreadId, streams: &[u64]) -> HashSet<u64> {
        let live = self.live_threads();
        let Some(entry) = live.get(id) else {
            return HashSet::new();
        };
        streams
            .iter()
            .copied()
            .filter(|wanted| entry.streaming.iter().any(|s| s.stream == *wanted))
            .collect()
    }

    /// The items still streaming, with their text so far: what a run that ends now cut off
    /// (actor.rs `finish_run` stores them as interrupted items).
    pub(in crate::core) fn unfinished_streams(&self, id: &ThreadId) -> Vec<StreamingText> {
        self.live_threads()
            .get(id)
            .map(|entry| entry.streaming.clone())
            .unwrap_or_default()
    }

    pub fn watch(&self, id: &ThreadId) -> (broadcast::Receiver<ThreadLive>, Vec<StreamingItem>) {
        let mut live = self.live_threads();
        let entry = live.entry(id.clone()).or_insert_with(new_live);
        entry.last_use = live_residency::next_use();
        let snapshot = entry
            .streaming
            .iter()
            .filter(|s| !s.hidden)
            .map(|s| {
                let (base, text) = s.sendable();
                StreamingItem {
                    stream_kind: s.kind,
                    item_id: s.item_id.clone(),
                    stream: s.stream,
                    base,
                    text: text.to_owned(),
                }
            })
            .collect();
        let rx = entry.tx.subscribe();
        // A watch is when another thread's entry is most often found idle (its viewer moved on);
        // this one is hot now (it has a receiver).
        live_residency::enforce(&mut live, self.inner.opts.live_idle_budget_bytes);
        self.inner.pressure.live_sweep.wake(); // it may leave with no hook: the sweep has work now
        (rx, snapshot)
    }
}
