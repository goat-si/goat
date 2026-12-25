//! #7315: [Host::set_thread_project], used by the client frame, thread.organize and the peer path.
//! Rules: `goat2_host_ports::thread_actions::move_project`.
use std::path::Path;

use goat2_contracts::{ProjectId, RunId, RuntimeMode, ThreadCard, ThreadId};
use goat2_host_ports::core::{branch::BranchTree, fork::source::read_source_lines};
use goat2_host_ports::thread_actions::move_project::{self as rules, MoveTarget};

use crate::api::Reason;
use crate::core::Host;
use crate::core::actor::Refusal;
use crate::core::commands::workspace::canonical_bounded;
use crate::worktree::{restore::card_is_busy, wiring::WorkspaceChangeGuard};

fn missing() -> Refusal {
    Refusal::passing(Reason::ThreadNotFound, "thread not found")
}

fn busy() -> Refusal {
    Refusal::passing(Reason::ThreadRunning, rules::BUSY)
}

fn internal(error: impl std::fmt::Display) -> Refusal {
    Refusal::new(Reason::Internal, error.to_string())
}

impl Host {
    /// Move a thread and its side chats to `project`, or out of its project. Every thread is
    /// reserved, checked and idle before the first write, so a refusal up to there changed nothing.
    /// Then each is written alone under its own fence, the main thread last. A refusal in between
    /// answers `partly_moved`, and the same move again takes the ones still elsewhere.
    ///
    /// The caller holds no thread's fence: ending an idle session waits for that thread's actor.
    pub async fn set_thread_project(
        &self,
        id: &ThreadId,
        project: Option<&ProjectId>,
        ceiling: Option<RuntimeMode>,
    ) -> Result<ThreadCard, Refusal> {
        let main = self.inner.store.card(id).ok_or_else(missing)?;
        rules::check(&main, false, ceiling.as_ref())?;
        let target = self.move_target(project).await?;
        let mut moved = false;
        // The second round takes a side chat that was started from the main thread meanwhile.
        for _ in 0..2 {
            let round = self.move_round(id, &target, ceiling.as_ref(), &mut moved);
            if let Err(refusal) = round.await {
                return Err(if moved {
                    let why = refusal.message;
                    Refusal::passing(
                        Reason::PartlyMoved,
                        format!(
                            "Some of this thread's chats did not move yet: {why} Move it again to finish."
                        ),
                    )
                } else {
                    refusal
                });
            }
        }
        self.inner.store.card(id).ok_or_else(missing)
    }

    async fn move_target(&self, project: Option<&ProjectId>) -> Result<MoveTarget, Refusal> {
        let root = match project {
            None => self.options().default_cwd.clone(),
            Some(id) => {
                let projects = self.inner.forge.projects().as_ref().map_err(internal)?;
                let found = projects.get(id, false).ok_or_else(|| {
                    Refusal::passing(Reason::ProjectNotFound, "project not found")
                })?;
                if found.archived_at.is_some() {
                    return Err(Refusal::passing(
                        Reason::NotAllowed,
                        "Project is archived. Restore it before moving threads to it.",
                    ));
                }
                found.workspace_root.as_str().to_owned()
            }
        };
        canonical_bounded(Path::new(&root)).await.map_err(|e| {
            if e.kind() == std::io::ErrorKind::TimedOut {
                Refusal::passing(Reason::WorkspaceNotResponding, e.to_string())
            } else {
                Refusal::passing(Reason::NotAvailable, "The project's folder is unavailable.")
            }
        })?;
        Ok(MoveTarget {
            project_id: project.cloned(),
            root,
        })
    }

    async fn move_round(
        &self,
        main: &ThreadId,
        target: &MoveTarget,
        ceiling: Option<&RuntimeMode>,
        moved: &mut bool,
    ) -> Result<(), Refusal> {
        let mut ids: Vec<ThreadId> = (self.inner.store.cards().into_iter())
            .filter(|card| card.side_chat_of.as_ref() == Some(main) && !target.holds(card))
            .map(|card| card.id)
            .collect();
        if !target.holds(&self.inner.store.card(main).ok_or_else(missing)?) {
            ids.push(main.clone());
        }
        // Held to the end of the round: a project delete takes the same reservation per thread.
        let mut reserved = Vec::with_capacity(ids.len());
        for id in &ids {
            reserved.push(WorkspaceChangeGuard::acquire(self, id).ok_or_else(busy)?);
        }
        for id in &ids {
            let card = self.inner.store.card(id).ok_or_else(missing)?;
            rules::check(&card, id != main, ceiling)?;
            if card_is_busy(self, &card) {
                return Err(busy());
            }
            if rules::loses_session(&card) && self.folder_changes(&card, target).await {
                rules::keeps_history(&card, self.last_run(id).await?.as_ref())?;
            }
        }
        for id in &ids {
            (self.stop_idle_session_for_workspace(id).await).map_err(|()| busy())?;
        }
        for id in &ids {
            self.move_one(id, id != main, target, ceiling).await?;
            *moved = true;
        }
        Ok(())
    }

    async fn move_one(
        &self,
        id: &ThreadId,
        with_main: bool,
        target: &MoveTarget,
        ceiling: Option<&RuntimeMode>,
    ) -> Result<(), Refusal> {
        // An unrelated line (a new title) may land after the read: read again once.
        for _ in 0..2 {
            let seen = self.inner.store.card(id).ok_or_else(missing)?;
            let new_folder = self.folder_changes(&seen, target).await;
            let head = if new_folder && rules::loses_session(&seen) {
                self.last_run(id).await?
            } else {
                None
            };
            let _fence = self.fence_lock(id).lock_owned().await;
            let out_of_use = (self.inner.runtime.lock().map_err(internal)?)
                .get(id)
                .is_some_and(|rt| rt.fenced.is_some());
            if out_of_use {
                return Err(Refusal::passing(
                    Reason::RestartRequired,
                    "The thread log failed to write; restart the host.",
                ));
            }
            let mut decided = Ok(true);
            let mut append = || {
                self.append_decided(id, |card| {
                    let events = if card.applied_seq != seen.applied_seq {
                        decided = Ok(false);
                        return Vec::new();
                    } else if card_is_busy(self, card) {
                        Err(busy())
                    } else {
                        rules::check(card, with_main, ceiling)
                            .and_then(|()| rules::events(card, target, new_folder, head.clone()))
                    };
                    events.unwrap_or_else(|refusal| {
                        decided = Err(refusal);
                        Vec::new()
                    })
                })
            };
            // Written while the project is live, so its delete cannot finish in between.
            let written = match &target.project_id {
                None => append(),
                Some(project) => (self.inner.forge.projects().as_ref().map_err(internal)?)
                    .while_live(project, |_| append())
                    .map_err(|e| Refusal::passing(Reason::ProjectNotFound, e.to_string()))?,
            };
            written.map_err(internal)?;
            if decided? {
                return Ok(());
            }
        }
        Err(busy())
    }

    /// A folder that cannot be read counts as another one: the thread leaves it.
    async fn folder_changes(&self, card: &ThreadCard, target: &MoveTarget) -> bool {
        let now = canonical_bounded(Path::new(card.resolved_cwd())).await;
        let then = canonical_bounded(Path::new(&target.root)).await;
        !matches!((now, then), (Ok(now), Ok(then)) if now == then)
    }

    async fn last_run(&self, id: &ThreadId) -> Result<Option<RunId>, Refusal> {
        let (store, id) = (self.inner.store.clone(), id.clone());
        let lines = tokio::task::spawn_blocking(move || read_source_lines(store.as_ref(), &id))
            .await
            .map_err(internal)?
            .map_err(|e| internal(e.message))?;
        Ok(BranchTree::from_lines(&lines, None).active_head)
    }

    /// Delete a thread for the delete of `project`, unless it moved out of that project meanwhile.
    pub(crate) async fn delete_project_thread(
        &self,
        project: &ProjectId,
        id: &ThreadId,
    ) -> Result<(), Refusal> {
        let Some(_reserved) = WorkspaceChangeGuard::acquire(self, id) else {
            return Err(Refusal::passing(
                Reason::ThreadRunning,
                "A thread of this project is changing its folder. Try again.",
            ));
        };
        match self.inner.store.card(id) {
            Some(card) if card.project_id.as_ref() == Some(project) => self.delete_thread(id).await,
            _ => Ok(()),
        }
    }
}
