//! The disconnect itself. It is written against [PurgeHost], so that it holds no host state of its own.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;
use std::time::Duration;

use async_trait::async_trait;
use goat2_contracts::*;

use super::plan::{
    Scan, connector_purge, fix, journal_sessions, memory_threads, scan_affected, sessions_since,
    to_rewrite,
};
use super::{GoogleDisconnectApi, PurgeHost, notices};
use crate::api::{Reason, Refusal};
use crate::connectors::ConnectorService;
use crate::connectors::google_purge::{PendingCleanup, PurgeJournal, PurgePhase, PurgeThread};
use crate::connectors::google_scope::Affected;
use crate::store::sqlite_space::{Compacted, compact_deleted};
use goat2_engine_api::{SessionHistory, SessionRemoved};

/// How long one engine may take to remove one session.
const SESSION_TIMEOUT: Duration = Duration::from_secs(120);
/// How often, and how many times, a thread that cannot stop yet is asked again.
const STOP_RETRY: Duration = Duration::from_secs(2);
const STOP_TRIES: usize = 15;

/// The disconnects of one host.
#[derive(Clone)]
pub struct GoogleDisconnect(pub Arc<dyn PurgeHost>);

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

impl GoogleDisconnect {
    /// Finish what a restart or a busy file interrupted.
    pub async fn resume(&self) {
        let Some(svc) = self.0.connectors() else {
            return;
        };
        for journal in svc.google_purges.all() {
            if let Err(refusal) = self.go_on(&svc, &journal.connector_id).await {
                tracing::warn!(connector = %journal.connector_id, message = %refusal.message,
                    "a connector disconnect is still unfinished");
            }
        }
        if !svc.google_purges.pending().is_empty() {
            let _one = svc.google_purges.running.lock().await;
            let pending = svc.google_purges.pending();
            let kept = self.clean_up(&svc, pending).await;
            let noted = kept.and_then(|kept| svc.google_purges.retried(&kept).map_err(internal));
            if let Err(refusal) = noted {
                tracing::warn!(message = %refusal.message, "connector cleanup is still pending");
            }
        }
    }

    /// Go on with a disconnect that has a journal. When it finished while this waited, the connector may
    /// be in use again, so nothing is started.
    async fn go_on(&self, svc: &Arc<ConnectorService>, connector: &str) -> Result<(), Refusal> {
        let _one = svc.google_purges.running.lock().await;
        self.finish_others(svc, connector).await?;
        match svc.google_purges.get(connector) {
            Some(journal) => self.finish_purge(svc, journal).await.map(drop),
            None => Ok(()),
        }
    }

    /// The person confirmed the disconnect. `finished` is [PurgeJournals::finished] when they did.
    async fn confirmed(
        &self,
        svc: &Arc<ConnectorService>,
        connector: &str,
        finished: u64,
    ) -> Result<GoogleDisconnectResult, Refusal> {
        let purges = &svc.google_purges;
        let _one = purges.running.lock().await;
        // The same disconnect ran while this waited, and this confirmation was for that data.
        if purges.finished(connector) != finished
            && let Some(result) = purges.last_result(connector)
        {
            return Ok(result);
        }
        self.finish_others(svc, connector).await?;
        let journal = match purges.get(connector) {
            Some(journal) => journal,
            None => {
                let journal = PurgeJournal {
                    connector_id: connector.to_owned(),
                    servers: installed_names(svc, connector),
                    confirmed_at: goat2_host_kit::util::now_rfc3339(),
                    phase: PurgePhase::Confirmed,
                    threads: BTreeMap::new(),
                    deleted: BTreeMap::new(),
                    uncertain: BTreeSet::new(),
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
        self.finish_purge(svc, journal).await
    }

    /// A half-rewritten thread has its new epoch fixed already. It is finished before the disconnect of
    /// `connector` gives the same thread a different one.
    async fn finish_others(
        &self,
        svc: &Arc<ConnectorService>,
        connector: &str,
    ) -> Result<(), Refusal> {
        for other in svc.google_purges.all() {
            if other.connector_id != connector && other.phase == PurgePhase::Fenced {
                self.finish_purge(svc, other).await.map_err(|_| {
                    Refusal::new(
                        Reason::NotAvailable,
                        "Another connector is still being disconnected. Try again once that is done.",
                    )
                })?;
            }
        }
        Ok(())
    }

    async fn finish_purge(
        &self,
        svc: &Arc<ConnectorService>,
        mut journal: PurgeJournal,
    ) -> Result<GoogleDisconnectResult, Refusal> {
        let purges = &svc.google_purges;
        self.sign_out(&journal).await?;
        if journal.phase == PurgePhase::Confirmed {
            self.fence_affected(svc, &mut journal).await?;
        }
        let result = self.remove_everything(svc, &mut journal).await?;
        self.uninstall(svc, &journal).await?;
        purges.keep_result(result.clone()).map_err(unfinished)?;
        purges
            .clear_unpurged(&journal.connector_id)
            .map_err(unfinished)?;
        purges.finish(&journal.connector_id).map_err(unfinished)?;
        purges.count_finished(&journal.connector_id);
        // Messages the person sent meanwhile start now, in these threads and in their side chats.
        for card in self.0.store().cards() {
            let held = |id: &ThreadId| journal.threads.contains_key(id);
            if held(&card.id) || card.side_chat_of.as_ref().is_some_and(held) {
                self.0.wake(&card.id);
            }
        }
        Ok(result)
    }

    async fn sign_out(&self, journal: &PurgeJournal) -> Result<(), Refusal> {
        for server in &journal.servers {
            match self.0.sign_out(server).await {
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
        let (host, svc, names) = (self.0.clone(), svc.clone(), journal.servers.clone());
        blocking(move || {
            for name in names {
                if svc.registry.get(&name).is_none() {
                    continue;
                }
                host.remove_server(&name)?;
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
        let (host, svc, connector) = (self.0.clone(), svc.clone(), connector.to_owned());
        blocking(move || scan_affected(host.store().as_ref(), &host.data_dir(), &svc, &connector))
            .await
    }

    /// Stop every affected thread, until reading them again adds none, then fix what is removed.
    async fn fence_affected(
        &self,
        svc: &Arc<ConnectorService>,
        journal: &mut PurgeJournal,
    ) -> Result<(), Refusal> {
        let mut stopped = BTreeSet::new();
        // Forks and restores that began before the journal was written have ended after this.
        let settle = async || drop(svc.google_purges.changes.write().await);
        settle().await;
        let (scan, found) = loop {
            let (scan, found) = self.scan_affected(svc, &journal.connector_id).await?;
            journal
                .uncertain
                .extend(scan.uncertain(svc, &journal.connector_id, &found));
            let rewrite = to_rewrite(self.0.store().as_ref(), &scan, &found);
            let new: Vec<_> = rewrite
                .iter()
                .filter(|(id, _)| !stopped.contains(*id))
                .map(|(id, affected)| (id.clone(), affected.is_some()))
                .collect();
            if new.is_empty() {
                break (scan, found);
            }
            for (id, _) in &new {
                let card = self.0.store().card(id);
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
                            asked: Default::default(),
                            inherited_title: false,
                            engine_sessions: Vec::new(),
                            done: false,
                        },
                    );
                }
            }
            // The fence is durable before a thread stops, so none starts again.
            svc.google_purges.put(journal.clone()).map_err(unfinished)?;
            settle().await;
            for (id, clear) in new {
                self.stop_for_purge(&id, clear).await?;
                stopped.insert(id);
            }
        };
        let store = self.0.store();
        let mut fixed = journal.clone();
        *journal = blocking(move || {
            fix(store.as_ref(), &mut fixed, &scan, &found)?;
            Ok(fixed)
        })
        .await?;
        svc.google_purges.put(journal.clone()).map_err(unfinished)
    }

    async fn stop_for_purge(&self, id: &ThreadId, clear: bool) -> Result<(), Refusal> {
        let mut tries = 0;
        loop {
            match self.0.stop(id, clear).await {
                Ok(()) => return Ok(()),
                Err(_) if self.0.store().card(id).is_none() => return Ok(()),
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
            let (store, thread) = (self.0.store(), id.clone());
            let files = journal.threads[&id].files.clone();
            blocking(move || {
                if store.card(&thread).is_none() {
                    return Ok(());
                }
                store
                    .purge_connector_data(&thread, &purge, &files)
                    .map(drop)
                    .map_err(|e| format!("thread {thread}: {e}"))
            })
            .await
            .map_err(|e| unfinished(e.message))?;
            self.0.forget_text(&id, &journal.threads[&id].new_epoch);
            if let Some(thread) = journal.threads.get_mut(&id) {
                thread.done = true;
            }
            svc.google_purges.put(journal.clone()).map_err(unfinished)?;
        }
        let since = memory_threads(journal);
        let memory_entries = self
            .0
            .memory()
            .purge_threads(since)
            .await
            .map_err(|e| unfinished(format!("Memory: {e}")))?;

        let data_dir = self.0.data_dir();
        let outputs: Vec<_> = memory_threads(journal)
            .keys()
            .map(|id| goat2_host_kit::output_spill::thread_folder(&data_dir, id))
            .collect();
        blocking(move || {
            for folder in outputs {
                match std::fs::remove_dir_all(folder) {
                    Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
                        return Err(format!("saved outputs: {}", e.kind()));
                    }
                    _ => {}
                }
            }
            Ok(())
        })
        .await
        .map_err(|e| unfinished(e.message))?;
        let receipts: Vec<String> = journal
            .deleted
            .values()
            .flat_map(|deleted| deleted.receipts.clone())
            .collect();
        blocking(move || crate::thread_actions::drop_recovery_copies(&data_dir, &receipts))
            .await
            .map_err(|e| unfinished(e.message))?;

        // Written before anything is asked to go: from here only files other programs hold can be left.
        let mut pending = svc.google_purges.pending();
        pending.store = true;
        for session in journal_sessions(journal) {
            if !pending.sessions.contains(session) {
                pending.sessions.push(session.clone());
            }
        }
        svc.google_purges
            .set_pending(pending.clone())
            .map_err(unfinished)?;
        let kept_engine_sessions = self.clean_up(svc, pending).await?;

        // An entry goes when its thread was purged, or is gone for good. Others are needed again.
        for entry in svc.google_access.threads(&journal.connector_id) {
            let id = &entry.thread_id;
            let gone = !self.0.data_dir().join("threads").join(id.as_str()).exists();
            if gone || journal.threads.contains_key(id) {
                svc.google_access
                    .forget(&journal.connector_id, id)
                    .map_err(unfinished)?;
            }
        }
        let purged = journal.threads.values().filter(|t| t.start_seq.is_some());
        Ok(GoogleDisconnectResult {
            connector_id: journal.connector_id.clone(),
            purged_threads: purged.count() as u32,
            purged_memory_entries: memory_entries as u32,
            removed_recovery_copies: journal.deleted.len() as u32,
            uncertain_threads: journal.uncertain.iter().cloned().collect(),
            kept_engine_sessions,
            pending_cleanup: !svc.google_purges.pending().is_empty(),
        })
    }

    /// Clear old database pages and remove engine sessions. What another program still holds stays in
    /// the pending file, and sessions that must stay are returned.
    async fn clean_up(
        &self,
        svc: &Arc<ConnectorService>,
        mut pending: PendingCleanup,
    ) -> Result<Vec<KeptEngineSession>, Refusal> {
        if pending.store {
            let store = self.0.store().clone();
            pending.store =
                // An error (a full disk, a lock) leaves old pages like a busy file does: try again.
                !blocking(move || Ok(store.scrub_after_purge().unwrap_or(false))).await?;
        }
        let mut kept = Vec::new();
        let mut again = Vec::new();
        while let Some(session) = pending.sessions.first().cloned() {
            let removed =
                tokio::time::timeout(SESSION_TIMEOUT, self.0.remove_session(&session)).await;
            pending.sessions.remove(0);
            let mut note = |found: Vec<std::path::PathBuf>| {
                for database in found {
                    if !pending.databases.contains(&database) {
                        pending.databases.push(database);
                    }
                }
            };
            let reason = match removed {
                Ok(Ok(SessionRemoved::Removed { databases })) => {
                    note(databases);
                    None
                }
                Ok(Ok(SessionRemoved::Missing { databases })) => {
                    note(databases);
                    Some(KeptEngineSessionReason::NotFound)
                }
                Ok(Ok(SessionRemoved::UsedElsewhere)) => {
                    Some(KeptEngineSessionReason::UsedOutsideGoat)
                }
                Ok(Ok(SessionRemoved::NotComparable)) => {
                    Some(KeptEngineSessionReason::NotComparable)
                }
                Ok(Ok(SessionRemoved::Unsupported)) => {
                    Some(KeptEngineSessionReason::EngineCannotDelete)
                }
                Ok(Err(_)) | Err(_) => {
                    again.push(session.clone());
                    Some(KeptEngineSessionReason::RetryLater)
                }
            };
            // Durable after each one, so a removed session is not asked for again and then missed.
            let mut rest = pending.clone();
            rest.sessions.extend(again.iter().cloned());
            svc.google_purges.set_pending(rest).map_err(internal)?;
            if let Some(reason) = reason {
                kept.push(KeptEngineSession {
                    thread_id: session.thread_id,
                    engine: session.engine_ref.driver.driver_kind().to_owned(),
                    reason,
                });
            }
        }
        pending.sessions = again;
        let databases = std::mem::take(&mut pending.databases);
        pending.databases = blocking(move || {
            Ok(databases
                .into_iter()
                .filter(|path| {
                    let free =
                        goat2_host_worktree::space::disk_space(path).map_or(0, |s| s.available);
                    // The error is not logged with its path: home paths are never logged.
                    !matches!(compact_deleted(path, free), Ok(Compacted::Done))
                })
                .collect())
        })
        .await?;
        svc.google_purges.set_pending(pending).map_err(internal)?;
        Ok(kept)
    }

    fn connectors(&self) -> Result<Arc<ConnectorService>, Refusal> {
        self.0
            .connectors()
            .ok_or_else(|| Refusal::new(Reason::NotAvailable, "Connector service unavailable."))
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
impl GoogleDisconnectApi for GoogleDisconnect {
    async fn preview(&self, connector_id: &str) -> Result<GoogleDisconnectPreview, Refusal> {
        let svc = self.connectors()?;
        let connector = known(&svc, connector_id)?;
        let (scan, found) = self.scan_affected(&svc, connector).await?;
        let uncertain = scan.uncertain(&svc, connector, &found);
        let threads: Vec<_> = found
            .iter()
            .filter(|(id, _)| self.0.store().card(id).is_some())
            .map(|(id, affected)| (id.clone(), affected.clone()))
            .collect();
        let (store, all) = (self.0.store(), found.clone());
        let (scan, sessions) = blocking(move || {
            let history = SessionHistory::default();
            let sessions = all.iter().filter_map(|(id, affected)| {
                let lines = scan.lines(store.as_ref(), id)?;
                Some(sessions_since(id, &lines, affected.start_seq, &history).len() as u32)
            });
            let sessions = sessions.sum::<u32>();
            Ok((scan, sessions))
        })
        .await?;
        let since = found
            .iter()
            .map(|(id, affected)| (id.as_str().to_owned(), affected.since.clone()))
            .collect();
        let memory = self
            .0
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
            uncertain_threads: uncertain.into_iter().collect(),
            irreversible: true,
            notices: notices::notices(),
            non_automatic_locations: notices::non_automatic_locations(),
            last_result: svc.google_purges.last_result(connector),
        })
    }

    async fn purge(&self, connector_id: &str) -> Result<GoogleDisconnectResult, Refusal> {
        let svc = self.connectors()?;
        let connector = known(&svc, connector_id)?;
        let host = self.clone();
        let finished = svc.google_purges.finished(connector);
        tokio::spawn(async move { host.confirmed(&svc, connector, finished).await })
            .await
            .map_err(unfinished)?
    }
}
