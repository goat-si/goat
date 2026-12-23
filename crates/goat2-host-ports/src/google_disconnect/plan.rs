//! What a disconnect of one connector reaches, and the journal that fixes it. Reads only.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use goat2_contracts::*;

use crate::connectors::ConnectorService;
use crate::connectors::google_purge::{
    DeletedThread, EngineSession, PurgeJournal, PurgePhase, PurgeThread,
};
use crate::connectors::google_scope::{Affected, ThreadFacts, affected, uncertain};
use crate::store::{ConnectorPurge, ThreadStore};
use goat2_engine_api::SessionHistory;

/// What one reading of every thread found.
pub(super) struct Scan {
    pub threads: BTreeMap<ThreadId, ThreadFacts>,
    /// Deleted threads that can still be restored, by the receipts that hold their copies.
    pub deleted: BTreeMap<ThreadId, Vec<String>>,
    /// The logs in those copies.
    copies: BTreeMap<ThreadId, Vec<LogLine>>,
    /// Threads whose log or recovery copy could not be read.
    unreadable: BTreeSet<ThreadId>,
}

impl Scan {
    /// The lines of a thread, or of the copy of a deleted one.
    pub fn lines(&self, store: &dyn ThreadStore, id: &ThreadId) -> Option<Vec<LogLine>> {
        match self.copies.get(id) {
            Some(lines) => Some(lines.clone()),
            None => store.read_after(id, 0).ok(),
        }
    }

    /// Threads whose data may stay: unreadable, gone while their engine session may not be, or run by
    /// an engine that hid its calls before the gateway kept a record.
    pub fn uncertain(
        &self,
        svc: &ConnectorService,
        connector: &str,
        found: &BTreeMap<ThreadId, Affected>,
    ) -> BTreeSet<ThreadId> {
        let mut ids = self.unreadable.clone();
        ids.extend(uncertain(&self.threads, found, svc.google_access.began()));
        ids.extend(
            svc.google_access
                .threads(connector)
                .into_iter()
                .map(|entry| entry.thread_id)
                .filter(|id| !self.threads.contains_key(id)),
        );
        ids
    }
}

/// The log in a deleted thread's recovery copy. A copy without its log has only the events, which get the
/// time `called_at`: when the thread first called a connector, or when it was made.
fn copied_lines(
    folder: &Path,
    bundle: crate::thread_actions::ThreadRestoreBundle,
    called_at: Option<String>,
) -> Vec<LogLine> {
    if let Ok(lines) = crate::store::read_copied_log(&folder.join("thread-files"))
        && !lines.is_empty()
    {
        return lines;
    }
    let at = called_at
        .or_else(|| bundle.card.created_at.clone().map(|at| at.0))
        .unwrap_or_default();
    (1u64..)
        .zip(bundle.events)
        .map(|(seq, event)| LogLine::new(seq, at.clone(), event))
        .collect()
}

fn scan(
    store: &dyn ThreadStore,
    data_dir: &Path,
    svc: &ConnectorService,
    connector: &str,
) -> Result<Scan, String> {
    let mut scan = Scan {
        threads: BTreeMap::new(),
        deleted: BTreeMap::new(),
        copies: BTreeMap::new(),
        unreadable: BTreeSet::new(),
    };
    let called_at: BTreeMap<_, _> = svc
        .google_access
        .threads(connector)
        .into_iter()
        .map(|entry| (entry.thread_id, entry.at))
        .collect();
    for card in store.cards() {
        match store.read_after(&card.id, 0) {
            Ok(lines) => {
                let mut facts = ThreadFacts::default();
                lines.iter().for_each(|line| facts.add(line));
                scan.threads.insert(card.id, facts);
            }
            Err(_) => {
                scan.unreadable.insert(card.id);
            }
        }
    }
    let receipts =
        crate::thread_actions::read_delete_receipts(data_dir).map_err(|e| e.to_string())?;
    for receipt in receipts {
        if receipt.snapshot_purged {
            continue;
        }
        let id = receipt.thread_id.clone();
        if scan.threads.contains_key(&id) {
            // A restored thread's old copy goes with the thread's own data.
            scan.deleted.entry(id).or_default().push(receipt.receipt_id);
            continue;
        }
        match crate::thread_actions::read_recovery_bundle(data_dir, &receipt, &receipt.receipt_id) {
            Ok((folder, bundle)) => {
                let lines = copied_lines(&folder, bundle, called_at.get(&id).cloned());
                let mut facts = ThreadFacts::default();
                lines.iter().for_each(|line| facts.add(line));
                scan.threads.insert(id.clone(), facts);
                scan.copies.insert(id.clone(), lines);
                scan.deleted.entry(id).or_default().push(receipt.receipt_id);
            }
            Err(_) => {
                scan.unreadable.insert(id);
            }
        }
    }
    Ok(scan)
}

/// The affected threads that still exist, and forks of them whose link has to follow a new epoch.
pub(super) fn to_rewrite(
    store: &dyn ThreadStore,
    scan: &Scan,
    found: &BTreeMap<ThreadId, Affected>,
) -> BTreeMap<ThreadId, Option<Affected>> {
    let live = |id: &ThreadId| store.card(id).is_some();
    let mut out: BTreeMap<_, _> = found
        .iter()
        .filter(|(id, _)| live(id))
        .map(|(id, affected)| (id.clone(), Some(affected.clone())))
        .collect();
    loop {
        let more: Vec<ThreadId> = scan
            .threads
            .iter()
            .filter(|(id, facts)| {
                !out.contains_key(*id)
                    && facts
                        .forked_from
                        .as_ref()
                        .is_some_and(|(source, _)| out.contains_key(source))
                    && live(id)
            })
            .map(|(id, _)| id.clone())
            .collect();
        if more.is_empty() {
            return out;
        }
        out.extend(more.into_iter().map(|id| (id, None)));
    }
}

/// The engine sessions that runs from `start` on used, with the provider instance of each.
pub(super) fn sessions_since(
    id: &ThreadId,
    lines: &[LogLine],
    start: u64,
    history: &SessionHistory,
) -> Vec<EngineSession> {
    let mut instance = None;
    let mut current: Option<EngineRef> = None;
    let mut found: Vec<EngineSession> = Vec::new();
    for line in lines {
        match &line.event {
            LogEvent::ThreadCreated(e) => {
                instance = Some(e.engine.provider_instance_id.clone());
                current.clone_from(&e.engine_ref);
            }
            LogEvent::ThreadChanged(e) => {
                if let Some(changed) = &e.provider_instance_id {
                    instance = Some(changed.clone());
                }
            }
            LogEvent::ProviderSwitched(e) => {
                instance = Some(e.provider_instance_id.clone());
                current = None;
            }
            LogEvent::SessionCleared(_) => current = None,
            LogEvent::BranchSwitched(e) => current.clone_from(&e.engine_ref),
            LogEvent::RunStarted(e) => {
                if e.engine_ref.is_some() {
                    current.clone_from(&e.engine_ref);
                }
            }
            _ => {}
        }
        if line.seq >= start
            && let (Some(engine_ref), Some(instance)) = (&current, &instance)
        {
            let session = EngineSession {
                thread_id: id.clone(),
                instance_id: instance.as_str().to_owned(),
                engine_ref: engine_ref.clone(),
                history: history.clone(),
            };
            if !found.contains(&session) {
                found.push(session);
            }
        }
    }
    found
}

/// What GOAT's log knows of the turns in a thread's engine sessions, which can hold copies of the turns of
/// the threads it was forked from.
fn session_history(
    id: &ThreadId,
    lines_of: &dyn Fn(&ThreadId) -> Option<Vec<LogLine>>,
) -> SessionHistory {
    let mut history = SessionHistory::default();
    let mut seen = BTreeSet::new();
    let mut next = Some((id.clone(), u64::MAX));
    while let Some((source, last)) = next.take().filter(|(id, _)| seen.insert(id.clone())) {
        let Some(lines) = lines_of(&source) else {
            break;
        };
        let mut runs = Vec::new();
        let mut open = None;
        for line in lines.iter().filter(|line| line.seq <= last) {
            let at = chrono::DateTime::parse_from_rfc3339(&line.at)
                .ok()
                .map(|at| at.timestamp_millis());
            match &line.event {
                LogEvent::ThreadCreated(e) => {
                    next = e
                        .forked_from
                        .as_ref()
                        .map(|fork| (fork.thread_id.clone(), fork.seq));
                }
                LogEvent::RunStarted(_) => open = at,
                LogEvent::RunAccepted(e) => {
                    history
                        .turns
                        .extend(e.engine_turn_ref.iter().map(|turn| turn.id.clone()));
                }
                LogEvent::RunFinished(_) => runs.extend(open.take().zip(at)),
                LogEvent::ItemCompleted(e) => {
                    if let TurnItemBody::Subagent {
                        child_session_id: Some(child),
                        ..
                    } = &e.item.body
                    {
                        history.subagents.insert(child.clone());
                    }
                }
                _ => {}
            }
        }
        if source == *id {
            history.runs = runs;
        } else {
            history.inherited_runs.extend(runs);
        }
    }
    history
}

/// Whether a fork has the title GOAT makes of its source's (`<title> fork`). When the source is gone, any
/// title of that form counts.
fn has_inherited_title(
    lines: &[LogLine],
    lines_of: &dyn Fn(&ThreadId) -> Option<Vec<LogLine>>,
) -> bool {
    let Some(LogEvent::ThreadCreated(created)) = lines.first().map(|line| &line.event) else {
        return false;
    };
    let (Some(fork), Some(title)) = (&created.forked_from, created.title.strip_suffix(" fork"))
    else {
        return false;
    };
    lines_of(&fork.thread_id).is_none_or(|source| {
        source.iter().any(|line| match &line.event {
            LogEvent::ThreadCreated(e) => e.title == title,
            LogEvent::ThreadChanged(e) => e.title.as_deref() == Some(title),
            _ => false,
        })
    })
}

/// Write the final threads, last lines, epochs, sessions and files into the journal.
pub(super) fn fix(
    store: &dyn ThreadStore,
    journal: &mut PurgeJournal,
    scan: &Scan,
    found: &BTreeMap<ThreadId, Affected>,
) -> Result<(), String> {
    let rewrite = to_rewrite(store, scan, found);
    journal.threads = BTreeMap::new();
    for (id, affected) in rewrite {
        let Some(card) = store.card(&id) else {
            continue;
        };
        let lines = store.read_after(&id, 0).map_err(|e| e.to_string())?;
        let engine_sessions = affected
            .as_ref()
            .map(|affected| {
                let history = session_history(&id, &|id| scan.lines(store, id));
                sessions_since(&id, &lines, affected.start_seq, &history)
            })
            .unwrap_or_default();
        let inherited_title = has_inherited_title(&lines, &|id| scan.lines(store, id));
        journal.threads.insert(
            id,
            PurgeThread {
                start_seq: affected.as_ref().map(|affected| affected.start_seq),
                since: affected.map(|affected| affected.since).unwrap_or_default(),
                cutoff_seq: lines.last().map_or(card.applied_seq, |line| line.seq),
                old_epoch: card.epoch,
                new_epoch: Epoch::new(uuid::Uuid::new_v4().to_string()),
                files: Vec::new(),
                asked: Default::default(),
                inherited_title,
                engine_sessions,
                done: false,
            },
        );
    }
    journal.deleted = scan
        .deleted
        .iter()
        .filter_map(|(id, receipts)| {
            let affected = found.get(id)?;
            // A thread that was restored is live, and its sessions are listed there.
            let engine_sessions = scan
                .copies
                .get(id)
                .map(|lines| {
                    let history = session_history(id, &|id| scan.lines(store, id));
                    sessions_since(id, lines, affected.start_seq, &history)
                })
                .unwrap_or_default();
            Some((
                id.clone(),
                DeletedThread {
                    since: affected.since.clone(),
                    receipts: receipts.clone(),
                    engine_sessions,
                },
            ))
        })
        .collect();
    let ids: Vec<ThreadId> = journal.threads.keys().cloned().collect();
    for id in ids {
        let (files, asked) = store
            .prepare_connector_purge(&id, &connector_purge(journal, &id))
            .map_err(|e| format!("thread {id}: {e}"))?;
        if let Some(thread) = journal.threads.get_mut(&id) {
            thread.files = files;
            thread.asked = asked;
        }
    }
    journal.phase = PurgePhase::Fenced;
    Ok(())
}

pub(super) fn connector_purge(journal: &PurgeJournal, id: &ThreadId) -> ConnectorPurge {
    let thread = &journal.threads[id];
    ConnectorPurge {
        connector_id: journal.connector_id.clone(),
        start_seq: thread.start_seq,
        cutoff_seq: thread.cutoff_seq,
        new_epoch: thread.new_epoch.clone(),
        inherited_title: thread.inherited_title,
        asked: thread.asked.clone(),
        epochs: journal
            .threads
            .iter()
            .map(|(id, t)| (id.clone(), (t.old_epoch.clone(), t.new_epoch.clone())))
            .collect(),
        engine_sessions: journal_sessions(journal)
            .map(|session| session.engine_ref.id.clone())
            .collect(),
    }
}

/// The engine sessions of every thread and deleted thread a journal covers.
pub(super) fn journal_sessions(journal: &PurgeJournal) -> impl Iterator<Item = &EngineSession> {
    let live = journal.threads.values().flat_map(|t| &t.engine_sessions);
    live.chain(journal.deleted.values().flat_map(|t| &t.engine_sessions))
}

pub(super) fn memory_threads(journal: &PurgeJournal) -> BTreeMap<String, String> {
    let live = journal
        .threads
        .iter()
        .filter(|(_, thread)| thread.start_seq.is_some())
        .map(|(id, thread)| (id, &thread.since));
    let deleted = journal.deleted.iter().map(|(id, d)| (id, &d.since));
    deleted
        .chain(live)
        .map(|(id, since)| (id.as_str().to_owned(), since.clone()))
        .collect()
}

/// Read every thread and find what a disconnect of `connector` affects now.
pub(super) fn scan_affected(
    store: &dyn ThreadStore,
    data_dir: &Path,
    svc: &ConnectorService,
    connector: &str,
) -> Result<(Scan, BTreeMap<ThreadId, Affected>), String> {
    let scan = scan(store, data_dir, svc, connector)?;
    let ledger = svc.google_access.threads(connector);
    let found = affected(connector, &scan.threads, &ledger);
    Ok((scan, found))
}
