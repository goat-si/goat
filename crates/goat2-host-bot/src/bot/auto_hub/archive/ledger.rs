//! Keep the rows owned by roster members. Machine-wide watchdog cursors, budgets
//! and unrelated workers are deliberately absent from the transfer schema.
use super::*;
use crate::api::WsHost;
use crate::bot::work_ledger::{
    self, FanoutState, RemoteWatch, StopRecord, WorkEntry, WorkLedger, WorkState,
};
use goat2_host_ports::bot::watchdog::{Notice, Outgoing, WatchdogAlert, notice_bot};

#[derive(Serialize, Deserialize, Clone, PartialEq)]
#[serde(deny_unknown_fields)]
pub(super) struct Rows {
    /// A bot's lane limit of earlier versions. They require the field and send it, so it stays in
    /// the transfer format: always written empty, and dropped when read ([merge]).
    lanes: BTreeMap<BotId, u32>,
    entries: Vec<WorkEntry>,
    stops: Vec<StopRecord>,
    fanout: BTreeMap<BotId, FanoutState>,
    outbox: Vec<Outgoing>,
    sent: Vec<String>,
    ended_runs: Vec<String>,
    remote_settled: Vec<String>,
}

fn caller(key: &str) -> Option<(&str, &str)> {
    key.strip_prefix("key:")?.split_once(':')
}

fn scoped(book: &WorkLedger, ids: &BTreeSet<BotId>, threads: &BTreeSet<ThreadId>) -> Rows {
    let entries: Vec<_> = book
        .entries
        .iter()
        .filter(|e| ids.contains(&e.bot_id))
        .cloned()
        .collect();
    let workers: BTreeSet<_> = entries
        .iter()
        .filter_map(|e| e.thread_id.as_ref().map(ThreadId::as_str))
        .collect();
    let requests: BTreeSet<_> = entries
        .iter()
        .filter_map(|e| e.request_id.as_deref())
        .collect();
    let sent = book
        .sent
        .iter()
        .filter(|key| {
            key.split(':')
                .any(|part| workers.contains(part) || ids.contains(&BotId::new(part)))
        })
        .cloned()
        .collect();
    let ended_runs = book
        .ended_runs
        .iter()
        .filter(|key| {
            key.split_once(':')
                .is_some_and(|(thread, _)| workers.contains(thread))
        })
        .cloned()
        .collect();
    let remote_settled = book
        .remote_settled
        .iter()
        .filter(|key| {
            requests.contains(key.as_str())
                || caller(key).is_some_and(|(id, _)| threads.contains(&ThreadId::new(id)))
        })
        .cloned()
        .collect();
    Rows {
        lanes: BTreeMap::new(),
        stops: book
            .stops
            .iter()
            .filter(|s| ids.contains(&s.bot_id))
            .cloned()
            .collect(),
        fanout: book
            .fanout
            .iter()
            .filter(|(id, _)| ids.contains(*id))
            .map(|(id, f)| (id.clone(), f.clone()))
            .collect(),
        outbox: book
            .outbox
            .iter()
            .filter(|o| ids.contains(notice_bot(&o.notice)))
            .cloned()
            .collect(),
        entries,
        sent,
        ended_runs,
        remote_settled,
    }
}

impl Rows {
    pub(super) fn remap(&mut self, inventory: &goat2_control::state::HubInventory) {
        let map = |key: &mut String| {
            if let Some(id) = inventory.placement_reference(key) {
                *key = id;
            }
        };
        for entry in &mut self.entries {
            map(&mut entry.work_key);
        }
        for stop in &mut self.stops {
            map(&mut stop.work_key);
        }
        for row in &mut self.outbox {
            match &mut row.notice {
                Notice::Promoted { promotion } => map(&mut promotion.work_key),
                Notice::StoppedAgain { work_key, .. } | Notice::JoinedNote { work_key, .. } => {
                    map(work_key)
                }
                Notice::Alert { alert } => match alert {
                    WatchdogAlert::Stalled { work_key, .. }
                    | WatchdogAlert::SilentDeath { work_key, .. }
                    | WatchdogAlert::OrphanedAsk { work_key, .. }
                    | WatchdogAlert::RemoteSilent { work_key, .. } => map(work_key),
                    WatchdogAlert::RunawayFanout { .. } => (),
                },
            }
        }
    }
}

fn check_store(host: &Host) -> ResultOf<()> {
    if let Some(data) = read(&work_ledger::path(host), MAX_BYTES)? {
        serde_json::from_slice::<WorkLedger>(&data).map_err(|_| "invalid work ledger")?;
    }
    Ok(())
}

pub(super) fn capture(
    host: &Host,
    roster: &Roster,
    threads: &BTreeSet<ThreadId>,
) -> ResultOf<Rows> {
    check_store(host)?;
    let ids = roster.values().map(BotId::new).collect();
    let mut rows = work_ledger::with(host, |book| scoped(book, &ids, threads));
    for e in &mut rows.entries {
        if e.state == WorkState::Running && e.remote.is_none() {
            if e.thread_id.is_none() {
                return Err("unresolved local work admission".into());
            }
            let machine = host
                .this_machine()
                .ok_or("worker machine unavailable")?
                .node_id;
            e.target_machine = Some(machine.clone());
            e.remote = Some(RemoteWatch {
                host: machine,
                correlations: Vec::new(),
                waiting_on_person: !e.asks.is_empty(),
            });
        }
    }
    clean(host, &rows)
}

pub(super) fn validate(rows: &Rows, map: &Mapping) -> ResultOf<()> {
    let mut seq = BTreeSet::new();
    let mut notices = BTreeSet::new();
    if rows.entries.iter().any(|e| {
        !map.bots.contains_key(&e.bot_id)
            || !seq.insert(e.seq)
            || (e.state == WorkState::Running && e.remote.is_none())
    }) || rows.stops.iter().any(|s| !map.bots.contains_key(&s.bot_id))
        || rows
            .lanes
            .keys()
            .chain(rows.fanout.keys())
            .any(|id| !map.bots.contains_key(id))
        || rows
            .outbox
            .iter()
            .any(|o| !map.bots.contains_key(notice_bot(&o.notice)) || !notices.insert(&o.id))
    {
        return Err("invalid Hub ledger scope".into());
    }
    Ok(())
}

fn notice_id(n: &mut Notice) -> &mut BotId {
    match n {
        Notice::Promoted { promotion } => &mut promotion.bot_id,
        Notice::StoppedAgain { bot_id, .. } | Notice::JoinedNote { bot_id, .. } => bot_id,
        Notice::Alert { alert } => match alert {
            WatchdogAlert::Stalled { bot_id, .. }
            | WatchdogAlert::SilentDeath { bot_id, .. }
            | WatchdogAlert::OrphanedAsk { bot_id, .. }
            | WatchdogAlert::RunawayFanout { bot_id, .. }
            | WatchdogAlert::RemoteSilent { bot_id, .. } => bot_id,
        },
    }
}

fn merge(book: &mut WorkLedger, mut rows: Rows, map: &Mapping) -> ResultOf<()> {
    let ids: BTreeSet<_> = map.bots.values().cloned().collect();
    let threads = map.threads.values().cloned().collect();
    let previous = scoped(book, &ids, &threads);
    let remap = |key: &mut String| {
        if let Some((id, tail)) = caller(key)
            && let Some(thread) = map.threads.get(&ThreadId::new(id))
        {
            *key = format!("key:{thread}:{tail}");
        }
    };
    for receipt in &mut rows.remote_settled {
        remap(receipt)
    }
    for entry in &mut rows.entries {
        if let Some(request) = &mut entry.request_id {
            remap(request)
        }
    }
    for receipt in &mut rows.sent {
        if let Some((bot, when)) = receipt
            .strip_prefix("bot-watchdog:fanout:")
            .and_then(|s| s.split_once(':'))
            && let Some(id) = map.bots.get(&BotId::new(bot))
        {
            *receipt = format!("bot-watchdog:fanout:{id}:{when}");
        }
    }
    let mut order: BTreeSet<_> = rows.entries.iter().map(|e| e.seq).collect();
    for o in &rows.outbox {
        if let Notice::Promoted { promotion } = &o.notice {
            order.insert(promotion.seq);
        }
    }
    // The ledger's persisted monotonic counter is private. Reserve the entire
    // ordered range in the same durable change as the rows, including promotions.
    let mut encoded = serde_json::to_value(&*book).map_err(|_| "cannot encode ledger")?;
    let mut next = encoded["nextSeq"]
        .as_u64()
        .ok_or("ledger counter unavailable")?;
    let mut seqs = BTreeMap::new();
    for seq in &order {
        next = next.checked_add(1).ok_or("ledger counter exhausted")?;
        seqs.insert(*seq, next);
    }
    for e in &mut rows.entries {
        e.bot_id = map.bots[&e.bot_id].clone();
        if let Some(earlier) = previous.entries.iter().find(|p| {
            p.bot_id == e.bot_id
                && p.work_key == e.work_key
                && p.request_id == e.request_id
                && p.thread_id == e.thread_id
        }) {
            seqs.insert(e.seq, earlier.seq);
        }
        e.seq = seqs[&e.seq];
    }
    for s in &mut rows.stops {
        s.bot_id = map.bots[&s.bot_id].clone();
    }
    rows.lanes.clear();
    rows.fanout = rows
        .fanout
        .into_iter()
        .map(|(id, f)| (map.bots[&id].clone(), f))
        .collect();
    for o in &mut rows.outbox {
        let id = notice_id(&mut o.notice);
        *id = map.bots[id].clone();
        if let Notice::Promoted { promotion } = &mut o.notice {
            promotion.seq = previous
                .outbox
                .iter()
                .find(|p| p.id == o.id)
                .and_then(|p| match &p.notice {
                    Notice::Promoted { promotion } => Some(promotion.seq),
                    _ => None,
                })
                .unwrap_or(seqs[&promotion.seq]);
        }
    }
    if previous == rows {
        return Ok(());
    }
    if !previous.entries.is_empty()
        || !previous.stops.is_empty()
        || !previous.fanout.is_empty()
        || !previous.outbox.is_empty()
        || rows
            .outbox
            .iter()
            .any(|o| book.sent.contains(&o.id) || book.outbox.iter().any(|p| p.id == o.id))
    {
        return Err("Hub ledger collision".into());
    }
    encoded["nextSeq"] = next.into();
    let mut merged: WorkLedger = serde_json::from_value(encoded).map_err(|_| "invalid ledger")?;
    merged.entries.extend(rows.entries);
    merged.stops.extend(rows.stops);
    merged.fanout.extend(rows.fanout);
    merged.outbox.extend(rows.outbox);
    for (target, add) in [
        (&mut merged.sent, rows.sent),
        (&mut merged.ended_runs, rows.ended_runs),
        (&mut merged.remote_settled, rows.remote_settled),
    ] {
        for receipt in add {
            if !target.contains(&receipt) {
                target.push(receipt)
            }
        }
    }
    *book = merged;
    Ok(())
}

pub(super) fn install(host: &Host, rows: &Rows, map: &Mapping) -> ResultOf<()> {
    check_store(host)?;
    if rows.entries.is_empty()
        && rows.outbox.is_empty()
        && rows.stops.is_empty()
        && rows.fanout.is_empty()
        && rows.sent.is_empty()
        && rows.ended_runs.is_empty()
        && rows.remote_settled.is_empty()
    {
        return Ok(());
    }
    work_ledger::change(host, |book| merge(book, rows.clone(), map))
        .map_err(|_| "cannot install Hub ledger")??;
    std::fs::OpenOptions::new()
        .write(true)
        .open(work_ledger::path(host))
        .and_then(|f| f.sync_all())
        .map_err(|_| "cannot sync Hub ledger")?;
    publication::sync(&host.options().data_dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bot::work_ledger::{WorkOrigin, WorkRequest};

    #[test]
    fn preserves_queue_order_worker_machine_and_local_ledger_on_replay() {
        let old = BotId::new("goat");
        let new = BotId::new("mapped");
        let source = ThreadId::new("source");
        let dest = ThreadId::new("dest");
        let map = Mapping {
            roster: Roster::new(),
            bots: BTreeMap::from([(old.clone(), new.clone())]),
            threads: BTreeMap::from([(source.clone(), dest)]),
        };
        let mut a = WorkLedger::default();
        let request = |bot: &BotId, name: &str| WorkRequest {
            bot_id: bot.clone(),
            work_key: name.into(),
            target_machine: Some("worker".into()),
            task: name.into(),
            origin: WorkOrigin::Person,
            resume: false,
            request_id: Some(format!("key:source:{name}")),
            remote: true,
        };
        for name in ["running", "first", "second"] {
            a.request(request(&old, name), 111);
        }
        // A sender of an earlier version keeps work queued and names its lane limit.
        for e in &mut a.entries[1..] {
            e.state = WorkState::Queued;
            e.started_at_ms = None;
        }
        let child = ThreadId::new("on-worker");
        assert!(a.remote_started(
            &old,
            "key:source:running",
            "report-correlation",
            Some(&child),
            120
        ));
        let mut b = WorkLedger::default();
        b.request(request(&BotId::new("local"), "local"), 100);
        let local = b.entries[0].clone();
        let mut rows = scoped(
            &a,
            &BTreeSet::from([old.clone()]),
            &BTreeSet::from([source]),
        );
        // The field stays in the format: receivers of an earlier version require it.
        assert_eq!(
            serde_json::to_value(&rows).unwrap()["lanes"],
            serde_json::json!({})
        );
        rows.lanes.insert(old, 1);
        validate(&rows, &map).unwrap();
        merge(&mut b, rows.clone(), &map).unwrap();
        let before = b.clone();
        merge(&mut b, rows, &map).unwrap();
        assert_eq!(b, before);
        assert_eq!(b.entries[0], local);
        assert_eq!(
            b.entries
                .iter()
                .filter(|e| e.bot_id == new && e.state == WorkState::Queued)
                .map(|w| w.work_key.as_str())
                .collect::<Vec<_>>(),
            ["first", "second"]
        );
        assert!(b.remote_request_bound(&new, "key:dest:running"));
        assert_eq!(b.remote_host_of(&child).as_deref(), Some("worker"));
        assert_eq!(
            b.entries[1].remote.as_ref().unwrap().correlations,
            ["report-correlation"]
        );
        assert!(b.entries.windows(2).all(|pair| pair[0].seq < pair[1].seq));
        // Until the bot is registered here its queued work is left alone, so a repeated install
        // still matches; then it starts.
        let release = |b: &mut WorkLedger, live: bool| {
            goat2_host_ports::bot::watchdog::release_queued(b, 130, |id| live && id == &new)
        };
        assert!(!release(&mut b, false));
        assert_eq!(b, before);
        assert!(release(&mut b, true));
        assert_eq!(b.running(&new), 3);
        assert_eq!(b.outbox.len(), 2);
    }
}
