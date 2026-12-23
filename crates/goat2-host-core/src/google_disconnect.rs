//! A confirmed disconnect of a Google Workspace connector: find what its data reached, stop those
//! threads, and remove it (docs/design/devlog/2026-12-23-google-disconnect-data-purge.md).
//!
//! 1. `Confirmed` is written before anything stops. From then on the connector cannot be signed in.
//! 2. The connector is signed out and the threads stop. This repeats until no thread is added.
//! 3. `Fenced` fixes the threads, their last lines, their new epochs and the files to delete.
//! 4. Logs, search rows, memory, recovery copies and engine sessions go. Every step can run again.
//! 5. The connector is uninstalled, the journal goes, and the threads take work again.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::*;
use goat2_host_ports::connectors::ConnectorService;
use goat2_host_ports::connectors::google_purge::{
    DeletedThread, EngineSession, PendingCleanup, PurgeJournal, PurgePhase, PurgeThread,
};
use goat2_host_ports::connectors::google_scope::{Affected, ThreadFacts, affected};
use goat2_host_ports::google_disconnect::GoogleDisconnectApi;
use goat2_thread_store::sqlite_space::{Compacted, compact_deleted};

use crate::api::{Reason, Refusal};
use crate::core::Host;
use crate::core::actor::Msg;
use crate::engine::{SessionRemoval, SessionRemoved};
use crate::store::{ConnectorPurge, ThreadStore};

mod notices;
#[cfg(test)]
mod real_codex_tests;
#[cfg(test)]
mod tests;

/// How long one engine may take to remove one session.
const SESSION_TIMEOUT: Duration = Duration::from_secs(120);
/// How often, and how many times, a thread that cannot stop yet is asked again.
const STOP_RETRY: Duration = Duration::from_secs(2);
const STOP_TRIES: usize = 15;
/// How often unfinished work is tried again while the host runs.
const RESUME_EVERY: Duration = Duration::from_secs(15 * 60);

/// What one reading of every thread found.
struct Scan {
    threads: BTreeMap<ThreadId, ThreadFacts>,
    /// Deleted threads that can still be restored, by the receipts that hold their copies.
    deleted: BTreeMap<ThreadId, Vec<String>>,
    /// Threads whose log or recovery copy could not be read.
    unreadable: BTreeSet<ThreadId>,
}

fn internal(what: impl std::fmt::Display) -> Refusal {
    Refusal::new(Reason::Internal, what.to_string())
}

fn unfinished(why: impl std::fmt::Display) -> Refusal {
    Refusal::new(
        Reason::NotAvailable,
        format!("The disconnect has started and will go on by itself. {why}"),
    )
}

/// Run blocking store work off the async threads.
async fn blocking<T: Send + 'static>(
    work: impl FnOnce() -> Result<T, String> + Send + 'static,
) -> Result<T, Refusal> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(internal)?
        .map_err(internal)
}

fn scan(host: &Host) -> Result<Scan, String> {
    let store = &host.inner.store;
    let mut scan = Scan {
        threads: BTreeMap::new(),
        deleted: BTreeMap::new(),
        unreadable: BTreeSet::new(),
    };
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
    let data_dir = &host.options().data_dir;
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
            Ok((_, bundle)) => {
                // The copy keeps no times. The thread's own time is the earliest any line can have.
                let at = bundle
                    .card
                    .created_at
                    .clone()
                    .map_or_else(String::new, |at| at.0);
                let mut facts = ThreadFacts::default();
                for (at_seq, event) in (1u64..).zip(bundle.events) {
                    facts.add(&LogLine::new(at_seq, at.clone(), event));
                }
                scan.threads.insert(id.clone(), facts);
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
fn to_rewrite(
    host: &Host,
    scan: &Scan,
    found: &BTreeMap<ThreadId, Affected>,
) -> BTreeMap<ThreadId, Option<Affected>> {
    let live = |id: &ThreadId| host.inner.store.card(id).is_some();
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
fn sessions_since(id: &ThreadId, lines: &[LogLine], start: u64) -> Vec<EngineSession> {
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
            };
            if !found.contains(&session) {
                found.push(session);
            }
        }
    }
    found
}

/// The engine turns and the run times GOAT's log knows for a thread and the threads it was forked
/// from, whose turns its engine session can hold as copies.
fn known_work(store: &dyn ThreadStore, id: &ThreadId) -> (BTreeSet<String>, Vec<(i64, i64)>) {
    let mut turns = BTreeSet::new();
    let mut runs = Vec::new();
    let mut seen = BTreeSet::new();
    let mut next = Some(id.clone());
    while let Some(id) = next.take().filter(|id| seen.insert(id.clone())) {
        let Ok(lines) = store.read_after(&id, 0) else {
            break;
        };
        let mut open = None;
        for line in &lines {
            let at = chrono::DateTime::parse_from_rfc3339(&line.at)
                .ok()
                .map(|at| at.timestamp_millis());
            match &line.event {
                LogEvent::ThreadCreated(e) => {
                    next = e.forked_from.as_ref().map(|fork| fork.thread_id.clone());
                }
                LogEvent::RunStarted(_) => open = at,
                LogEvent::RunAccepted(e) => {
                    turns.extend(e.engine_turn_ref.iter().map(|turn| turn.id.clone()));
                }
                LogEvent::RunFinished(_) => runs.extend(open.take().zip(at)),
                _ => {}
            }
        }
    }
    (turns, runs)
}

impl Host {
    /// Whether an unfinished disconnect holds this thread.
    pub(crate) fn purge_fences(&self, id: &ThreadId) -> bool {
        self.inner
            .mcp
            .connectors()
            .is_some_and(|svc| svc.google_purges.fences(id))
    }

    /// Whether any disconnect is unfinished: a restored thread could bring its data back.
    pub(crate) fn purge_unfinished(&self) -> bool {
        self.inner
            .mcp
            .connectors()
            .is_some_and(|svc| !svc.google_purges.all().is_empty())
    }

    /// Finish what a restart or a busy file interrupted: once at the start, then from time to time.
    pub(crate) fn spawn_google_purge_resume(&self) {
        let host = self.clone();
        let task = tokio::spawn(async move {
            loop {
                host.resume_google_purges().await;
                tokio::time::sleep(RESUME_EVERY).await;
            }
        });
        self.track(&task);
    }

    pub(crate) async fn resume_google_purges(&self) {
        let Some(svc) = self.inner.mcp.connectors().cloned() else {
            return;
        };
        for journal in svc.google_purges.all() {
            if let Err(refusal) = self.purge_google(&svc, &journal.connector_id).await {
                tracing::warn!(connector = %journal.connector_id, message = %refusal.message,
                    "a connector disconnect is still unfinished");
            }
        }
        if !svc.google_purges.pending().is_empty() {
            let _one = svc.google_purges.running.lock().await;
            let pending = svc.google_purges.pending();
            if let Err(refusal) = self.clean_up(&svc, pending).await {
                tracing::warn!(message = %refusal.message, "connector cleanup is still pending");
            }
        }
    }

    async fn purge_google(
        &self,
        svc: &Arc<ConnectorService>,
        connector: &str,
    ) -> Result<GoogleDisconnectResult, Refusal> {
        let purges = &svc.google_purges;
        let _one = purges.running.lock().await;
        let mut journal = match purges.get(connector) {
            Some(journal) => journal,
            None => {
                let journal = PurgeJournal {
                    connector_id: connector.to_owned(),
                    servers: installed_names(svc, connector),
                    confirmed_at: crate::util::now_rfc3339(),
                    phase: PurgePhase::Confirmed,
                    threads: BTreeMap::new(),
                    deleted: BTreeMap::new(),
                };
                purges.put(journal.clone()).map_err(internal)?;
                if let Err(refusal) = self.sign_out(&journal).await {
                    // Nothing was stopped or removed. The person is still connected and can retry.
                    purges.finish(connector).map_err(internal)?;
                    return Err(refusal);
                }
                journal
            }
        };
        self.sign_out(&journal).await?;
        if journal.phase == PurgePhase::Confirmed {
            self.fence_affected(svc, &mut journal).await?;
        }
        let result = self.remove_everything(svc, &mut journal).await?;
        self.uninstall(svc, &journal).await?;
        purges.finish(connector).map_err(unfinished)?;
        for id in journal.threads.keys() {
            // Messages the person sent meanwhile start now.
            self.send(id, Msg::Tick);
        }
        Ok(result)
    }

    async fn sign_out(&self, journal: &PurgeJournal) -> Result<(), Refusal> {
        let Some(oauth) = self.inner.mcp.oauth() else {
            return Ok(());
        };
        for server in &journal.servers {
            match oauth.revoke(server).await {
                Ok(()) | Err(McpOAuthErrorCode::NotHttpServer) => {}
                Err(code) => {
                    return Err(Refusal::new(
                        Reason::NotAvailable,
                        format!("Could not sign out of Google: {}", code.message()),
                    ));
                }
            }
        }
        Ok(())
    }

    /// Remove the connector itself, under every name it was installed. Its server entry goes first, so
    /// a record that is left means there is still something to do.
    async fn uninstall(
        &self,
        svc: &Arc<ConnectorService>,
        journal: &PurgeJournal,
    ) -> Result<(), Refusal> {
        let (host, svc, names) = (self.clone(), svc.clone(), journal.servers.clone());
        blocking(move || {
            for name in names {
                if svc.registry.get(&name).is_none() {
                    continue;
                }
                let servers = host
                    .inner
                    .mcp
                    .mcp_servers()
                    .as_ref()
                    .map_err(Clone::clone)?;
                match servers.remove(&host.inner.settings, &name) {
                    Ok(()) | Err(crate::mcp_servers::McpServerError::NotFound(_)) => {}
                    Err(e) => return Err(e.to_string()),
                }
                svc.proxy_pool.evict_connector(&name);
                svc.health.reset(&name);
                svc.registry.remove(&name).map_err(|e| e.to_string())?;
            }
            Ok(())
        })
        .await
        .map_err(|e| unfinished(e.message))
    }

    async fn scan_affected(
        &self,
        svc: &Arc<ConnectorService>,
        connector: &str,
    ) -> Result<(Scan, BTreeMap<ThreadId, Affected>), Refusal> {
        let (host, svc, connector) = (self.clone(), svc.clone(), connector.to_owned());
        blocking(move || {
            let scan = scan(&host)?;
            let ledger = svc.google_access.threads(&connector);
            let found = affected(&connector, &scan.threads, &ledger);
            Ok((scan, found))
        })
        .await
    }

    /// Stop every affected thread, until reading them again adds none, then fix what is removed.
    async fn fence_affected(
        &self,
        svc: &Arc<ConnectorService>,
        journal: &mut PurgeJournal,
    ) -> Result<(), Refusal> {
        let mut stopped = BTreeSet::new();
        let (scan, found) = loop {
            let (scan, found) = self.scan_affected(svc, &journal.connector_id).await?;
            let rewrite = to_rewrite(self, &scan, &found);
            let new: Vec<_> = rewrite
                .iter()
                .filter(|(id, _)| !stopped.contains(*id))
                .map(|(id, affected)| (id.clone(), affected.is_some()))
                .collect();
            if new.is_empty() {
                break (scan, found);
            }
            for (id, _) in &new {
                let card = self.inner.store.card(id);
                if let Some(card) = card {
                    journal.threads.insert(
                        id.clone(),
                        PurgeThread {
                            start_seq: None,
                            since: String::new(),
                            cutoff_seq: 0,
                            old_epoch: card.epoch.clone(),
                            new_epoch: card.epoch,
                            files: Vec::new(),
                            engine_sessions: Vec::new(),
                            done: false,
                        },
                    );
                }
            }
            // The fence is durable before a thread stops, so none starts again.
            svc.google_purges.put(journal.clone()).map_err(unfinished)?;
            for (id, clear) in new {
                self.stop_for_purge(&id, clear).await?;
                stopped.insert(id);
            }
        };
        let host = self.clone();
        let mut fixed = journal.clone();
        *journal = blocking(move || {
            fix(&host, &mut fixed, &scan, &found)?;
            Ok(fixed)
        })
        .await?;
        svc.google_purges.put(journal.clone()).map_err(unfinished)
    }

    async fn stop_for_purge(&self, id: &ThreadId, clear: bool) -> Result<(), Refusal> {
        let mut tries = 0;
        loop {
            let asked =
                crate::core::commands::ask(self, id, |reply| Msg::StopForPurge { clear, reply });
            match asked.await {
                Ok(()) => return Ok(()),
                Err(_) if self.inner.store.card(id).is_none() => return Ok(()),
                Err(refusal) => {
                    tries += 1;
                    if tries >= STOP_TRIES {
                        return Err(unfinished(refusal.message));
                    }
                    tokio::time::sleep(STOP_RETRY).await;
                }
            }
        }
    }

    async fn remove_everything(
        &self,
        svc: &Arc<ConnectorService>,
        journal: &mut PurgeJournal,
    ) -> Result<GoogleDisconnectResult, Refusal> {
        let ids: Vec<ThreadId> = journal.threads.keys().cloned().collect();
        for id in ids {
            if journal.threads[&id].done {
                continue;
            }
            let purge = connector_purge(journal, &id);
            let (host, thread) = (self.clone(), id.clone());
            let files = journal.threads[&id].files.clone();
            blocking(move || {
                if host.inner.store.card(&thread).is_none() {
                    return Ok(());
                }
                host.inner
                    .store
                    .purge_connector_data(&thread, &purge, &files)
                    .map(drop)
                    .map_err(|e| format!("thread {thread}: {e}"))
            })
            .await
            .map_err(|e| unfinished(e.message))?;
            self.forget_purged_text(&id, &journal.threads[&id].new_epoch);
            if let Some(thread) = journal.threads.get_mut(&id) {
                thread.done = true;
            }
            svc.google_purges.put(journal.clone()).map_err(unfinished)?;
        }
        let since = memory_threads(journal);
        let memory_entries = self
            .inner
            .secrets
            .memory()
            .purge_threads(since)
            .await
            .map_err(|e| unfinished(format!("Memory: {e}")))?;

        let data_dir = self.options().data_dir.clone();
        let receipts: Vec<String> = journal
            .deleted
            .values()
            .flat_map(|deleted| deleted.receipts.clone())
            .collect();
        blocking(move || crate::thread_actions::drop_recovery_copies(&data_dir, &receipts))
            .await
            .map_err(|e| unfinished(e.message))?;

        // Written first: from here only files other programs hold can be left.
        let mut pending = svc.google_purges.pending();
        pending.store = true;
        for thread in journal.threads.values() {
            for session in &thread.engine_sessions {
                if !pending.sessions.contains(session) {
                    pending.sessions.push(session.clone());
                }
            }
        }
        svc.google_purges
            .set_pending(pending.clone())
            .map_err(unfinished)?;
        let kept_engine_sessions = self.clean_up(svc, pending).await?;

        let (scan, _) = self.scan_affected(svc, &journal.connector_id).await?;
        for entry in svc.google_access.threads(&journal.connector_id) {
            if !scan.unreadable.contains(&entry.thread_id) {
                svc.google_access
                    .forget(&journal.connector_id, &entry.thread_id)
                    .map_err(unfinished)?;
            }
        }
        let purged = journal.threads.values().filter(|t| t.start_seq.is_some());
        Ok(GoogleDisconnectResult {
            connector_id: journal.connector_id.clone(),
            purged_threads: purged.count() as u32,
            purged_memory_entries: memory_entries as u32,
            removed_recovery_copies: journal.deleted.len() as u32,
            uncertain_threads: scan.unreadable.into_iter().collect(),
            kept_engine_sessions,
            pending_cleanup: !svc.google_purges.pending().is_empty(),
        })
    }

    /// Drop what this process and its clients still hold of a thread's old text.
    fn forget_purged_text(&self, id: &ThreadId, epoch: &Epoch) {
        self.runtime_update(id, |rt| {
            rt.last_answer.clear();
            rt.report = None;
        });
        self.reset_live(id, epoch.clone());
        self.publish_refreshed(id);
    }

    /// Clear old database pages and remove engine sessions. What another program still holds stays in
    /// the pending file, and sessions that must stay are returned.
    async fn clean_up(
        &self,
        svc: &Arc<ConnectorService>,
        mut pending: PendingCleanup,
    ) -> Result<Vec<KeptEngineSession>, Refusal> {
        if pending.store {
            let store = self.inner.store.clone();
            pending.store =
                !blocking(move || store.scrub_after_purge().map_err(|e| e.to_string())).await?;
        }
        let mut kept = Vec::new();
        for session in std::mem::take(&mut pending.sessions) {
            let removed =
                tokio::time::timeout(SESSION_TIMEOUT, self.remove_session(&session)).await;
            let reason = match removed {
                Ok(Ok(
                    SessionRemoved::Removed { databases } | SessionRemoved::Missing { databases },
                )) => {
                    for database in databases {
                        if !pending.databases.contains(&database) {
                            pending.databases.push(database);
                        }
                    }
                    continue;
                }
                Ok(Ok(SessionRemoved::UsedElsewhere)) => KeptEngineSessionReason::UsedOutsideGoat,
                Ok(Ok(SessionRemoved::NotComparable)) => KeptEngineSessionReason::NotComparable,
                Ok(Ok(SessionRemoved::Unsupported)) => KeptEngineSessionReason::EngineCannotDelete,
                Ok(Err(_)) | Err(_) => {
                    pending.sessions.push(session.clone());
                    KeptEngineSessionReason::RetryLater
                }
            };
            kept.push(KeptEngineSession {
                thread_id: session.thread_id,
                engine: session.engine_ref.driver.driver_kind().to_owned(),
                reason,
            });
        }
        let databases = std::mem::take(&mut pending.databases);
        pending.databases = blocking(move || {
            Ok(databases
                .into_iter()
                .filter(|path| {
                    let free = crate::worktree::space::disk_space(path).map_or(0, |s| s.available);
                    // The error is not logged with its path: home paths are never logged.
                    !matches!(compact_deleted(path, free), Ok(Compacted::Done))
                })
                .collect())
        })
        .await?;
        svc.google_purges.set_pending(pending).map_err(internal)?;
        Ok(kept)
    }

    async fn remove_session(&self, session: &EngineSession) -> Result<SessionRemoved, String> {
        let (factory, target, _) = self
            .inner
            .providers
            .factory_for_start(&session.instance_id)?;
        let (store, id) = (self.inner.store.clone(), session.thread_id.clone());
        let (known_turns, runs) =
            tokio::task::spawn_blocking(move || known_work(store.as_ref(), &id))
                .await
                .map_err(|e| e.to_string())?;
        factory
            .remove_session(SessionRemoval {
                session: session.engine_ref.clone(),
                target,
                known_turns,
                runs,
            })
            .await
            .map_err(|e| e.to_string())
    }
}

/// The names `connector` is installed under, and its own id.
fn installed_names(svc: &ConnectorService, connector: &str) -> Vec<String> {
    let mut names = vec![connector.to_owned()];
    for record in svc.registry.list() {
        if record.catalog_preset_id.as_deref() == Some(connector) && record.id != connector {
            names.push(record.id);
        }
    }
    names
}

/// Write the final threads, last lines, epochs, sessions and files into the journal.
fn fix(
    host: &Host,
    journal: &mut PurgeJournal,
    scan: &Scan,
    found: &BTreeMap<ThreadId, Affected>,
) -> Result<(), String> {
    let store = &host.inner.store;
    let rewrite = to_rewrite(host, scan, found);
    journal.threads = BTreeMap::new();
    for (id, affected) in rewrite {
        let Some(card) = store.card(&id) else {
            continue;
        };
        let lines = store.read_after(&id, 0).map_err(|e| e.to_string())?;
        let engine_sessions = affected
            .as_ref()
            .map(|affected| sessions_since(&id, &lines, affected.start_seq))
            .unwrap_or_default();
        journal.threads.insert(
            id,
            PurgeThread {
                start_seq: affected.as_ref().map(|affected| affected.start_seq),
                since: affected.map(|affected| affected.since).unwrap_or_default(),
                cutoff_seq: lines.last().map_or(card.applied_seq, |line| line.seq),
                old_epoch: card.epoch,
                new_epoch: Epoch::new(uuid::Uuid::new_v4().to_string()),
                files: Vec::new(),
                engine_sessions,
                done: false,
            },
        );
    }
    journal.deleted = scan
        .deleted
        .iter()
        .filter_map(|(id, receipts)| {
            let since = found.get(id)?.since.clone();
            Some((
                id.clone(),
                DeletedThread {
                    since,
                    receipts: receipts.clone(),
                },
            ))
        })
        .collect();
    let ids: Vec<ThreadId> = journal.threads.keys().cloned().collect();
    for id in ids {
        let files = store
            .connector_purge_files(&id, &connector_purge(journal, &id))
            .map_err(|e| format!("thread {id}: {e}"))?;
        if let Some(thread) = journal.threads.get_mut(&id) {
            thread.files = files;
        }
    }
    journal.phase = PurgePhase::Fenced;
    Ok(())
}

fn connector_purge(journal: &PurgeJournal, id: &ThreadId) -> ConnectorPurge {
    let thread = &journal.threads[id];
    ConnectorPurge {
        connector_id: journal.connector_id.clone(),
        start_seq: thread.start_seq,
        cutoff_seq: thread.cutoff_seq,
        new_epoch: thread.new_epoch.clone(),
        epochs: journal
            .threads
            .iter()
            .map(|(id, t)| (id.clone(), (t.old_epoch.clone(), t.new_epoch.clone())))
            .collect(),
        engine_sessions: journal
            .threads
            .values()
            .flat_map(|t| &t.engine_sessions)
            .map(|session| session.engine_ref.id.clone())
            .collect(),
    }
}

fn memory_threads(journal: &PurgeJournal) -> BTreeMap<String, String> {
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

fn known(svc: &ConnectorService, connector_id: &str) -> Result<&'static str, Refusal> {
    let preset = svc
        .registry
        .get(connector_id)
        .and_then(|record| record.catalog_preset_id);
    google_workspace_connector(preset.as_deref().unwrap_or(connector_id)).ok_or_else(|| {
        Refusal::new(
            Reason::InvalidRequest,
            "Only Google Workspace connectors have a data disconnect.",
        )
    })
}

#[async_trait]
impl GoogleDisconnectApi for Host {
    async fn preview(&self, connector_id: &str) -> Result<GoogleDisconnectPreview, Refusal> {
        let svc = self.connectors_for_purge()?;
        let connector = known(&svc, connector_id)?;
        let (scan, found) = self.scan_affected(&svc, connector).await?;
        let host = self.clone();
        let (threads, sessions) = {
            let ids: Vec<_> = found
                .iter()
                .filter(|(id, _)| self.inner.store.card(id).is_some())
                .map(|(id, affected)| (id.clone(), affected.clone()))
                .collect();
            let count = ids.clone();
            let sessions = blocking(move || {
                Ok(count
                    .iter()
                    .filter_map(|(id, affected)| {
                        let lines = host.inner.store.read_after(id, 0).ok()?;
                        Some(sessions_since(id, &lines, affected.start_seq).len() as u32)
                    })
                    .sum::<u32>())
            })
            .await?;
            (ids, sessions)
        };
        let since = found
            .iter()
            .map(|(id, affected)| (id.as_str().to_owned(), affected.since.clone()))
            .collect();
        let memory = self
            .inner
            .secrets
            .memory()
            .count_thread_entries(since)
            .await
            .map_err(internal)?;
        let turns = threads
            .iter()
            .filter_map(|(id, affected)| Some((scan.threads.get(id)?, affected.start_seq)))
            .flat_map(|(facts, start)| facts.runs.iter().filter(move |r| r.start_seq >= start))
            .count();
        Ok(GoogleDisconnectPreview {
            connector_id: connector.to_owned(),
            affected_threads: threads.len() as u32,
            affected_turns: turns as u32,
            affected_child_threads: threads.iter().filter(|(_, a)| a.derived).count() as u32,
            affected_memory_entries: memory as u32,
            affected_engine_sessions: sessions,
            lost_recovery_copies: scan
                .deleted
                .keys()
                .filter(|id| found.contains_key(*id))
                .count() as u32,
            uncertain_threads: scan.unreadable.into_iter().collect(),
            irreversible: true,
            notices: notices::notices(),
            non_automatic_locations: notices::non_automatic_locations(),
        })
    }

    async fn purge(&self, connector_id: &str) -> Result<GoogleDisconnectResult, Refusal> {
        let svc = self.connectors_for_purge()?;
        let connector = known(&svc, connector_id)?;
        let host = self.clone();
        tokio::spawn(async move { host.purge_google(&svc, connector).await })
            .await
            .map_err(unfinished)?
    }
}

impl Host {
    fn connectors_for_purge(&self) -> Result<Arc<ConnectorService>, Refusal> {
        self.inner
            .mcp
            .connectors()
            .cloned()
            .ok_or_else(|| Refusal::new(Reason::NotAvailable, "Connector service unavailable."))
    }
}
