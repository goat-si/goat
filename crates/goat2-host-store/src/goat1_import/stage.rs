//! Imported threads are built in a staging store under `threads/.restore-staging-goat1-<uuid>` and
//! then moved into the live store one by one with `ThreadStore::restore_from_staged_dir` (the same
//! atomic, crash-safe install a thread restore uses), so a thread appears whole or not at all.
//! A staging folder left by a crash is removed by the store's next start (`.restore-staging-*`).

use std::path::{Path, PathBuf};

use goat2_contracts::{
    ChatAttachment, DeliveredAs, DeliveryOutcome, InputDelivered, ItemCompleted, LogEvent,
    RunAccepted, RunFinished, RunStarted, ThreadChanged, ThreadId,
};
use goat2_thread_store::{Store, StoreError, StoreOptions};

use super::Goat1ImportError;
use super::convert::{ThreadPlan, item_attachments_mut};
use super::source::AttachmentFiles;

/// Name prefix of the staging folder inside `threads/`.
pub(super) const STAGING_PREFIX: &str = ".restore-staging-goat1-";

/// What one staged thread holds.
#[derive(Debug, Default, Clone, Copy)]
pub(super) struct Counts {
    pub runs: u32,
    pub items: u32,
    pub items_skipped: u32,
    pub attachments_copied: u32,
    pub attachments_skipped: u32,
}

/// A store error as a problem line: no paths.
pub(super) fn store_detail(e: &StoreError) -> String {
    match e {
        StoreError::Io(io) => format!("i/o error ({:?})", io.kind()),
        other => other.to_string(),
    }
}

/// The staging folder; removed when dropped.
pub(super) struct StagingRoot(PathBuf);

impl StagingRoot {
    pub(super) fn thread_dir(&self, id: &ThreadId) -> PathBuf {
        self.0.join("threads").join(id.as_str())
    }
}

impl Drop for StagingRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The staging store. Fields drop in order: the store closes before its folder goes.
pub(super) struct Staging {
    store: Store,
    root: StagingRoot,
}

impl Staging {
    pub(super) fn open(data_dir: &Path) -> Result<Self, Goat1ImportError> {
        let path = data_dir
            .join("threads")
            .join(format!("{STAGING_PREFIX}{}", uuid::Uuid::new_v4()));
        let root = StagingRoot(path.clone());
        // The live store syncs the whole staged folder before it publishes one.
        let (store, _) = Store::open(
            &path,
            StoreOptions {
                fsync: false,
                ..StoreOptions::default()
            },
        )
        .map_err(|e| {
            Goat1ImportError::Target(format!("cannot prepare the import: {}", store_detail(&e)))
        })?;
        Ok(Self { store, root })
    }

    pub(super) fn store(&self) -> &Store {
        &self.store
    }

    /// Close the staging store (no file of a staged thread stays open) and keep its folder.
    pub(super) fn close(self) -> Result<StagingRoot, Goat1ImportError> {
        let Staging { store, root } = self;
        store.close().map_err(|e| {
            Goat1ImportError::Target(format!("cannot finish the import: {}", store_detail(&e)))
        })?;
        Ok(root)
    }
}

/// Write one planned thread into the staging store. An item the store refuses is left out and
/// counted; anything else fails the thread (its staged folder is never installed).
pub(super) fn stage_thread(
    store: &Store,
    plan: &ThreadPlan,
    files: &AttachmentFiles,
) -> Result<Counts, String> {
    let mut counts = Counts::default();
    store
        .create_thread_at(
            Some(plan.id.clone()),
            plan.created.clone(),
            &plan.created_at,
        )
        .map_err(|e| format!("the thread could not be created: {}", store_detail(&e)))?;
    for run in &plan.runs {
        let input_id = run.input.as_ref().map(|i| i.input_id.clone());
        let mut head = Vec::with_capacity(4);
        if let Some(input) = &run.input {
            let mut input = input.clone();
            copy_attachments(store, plan, &mut input.attachments, files, &mut counts);
            head.push(LogEvent::InputAccepted(input));
        }
        head.push(LogEvent::RunStarted(RunStarted {
            run_id: run.run_id.clone(),
            input_ids: input_id.iter().cloned().collect(),
            generation: 0,
            engine_ref: None,
        }));
        head.push(LogEvent::RunAccepted(RunAccepted {
            run_id: run.run_id.clone(),
            engine_turn_ref: None,
            actual_execution: None,
        }));
        if let Some(input_id) = input_id {
            head.push(LogEvent::InputDelivered(InputDelivered {
                input_id,
                run_id: run.run_id.clone(),
                delivered_as: DeliveredAs::Turn,
                outcome: DeliveryOutcome::Accepted,
            }));
        }
        store
            .append_at(&plan.id, head, &run.start_at)
            .map_err(|e| format!("run {} could not start: {}", run.run_id, store_detail(&e)))?;
        for (at, item) in &run.items {
            let mut item = item.clone();
            if let Some(list) = item_attachments_mut(&mut item.body) {
                copy_attachments(store, plan, list, files, &mut counts);
            }
            let event = LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run.run_id.clone(),
                item,
                engine_locator: None,
                blob: None,
                full_item: None,
            }));
            match store.append_at(&plan.id, vec![event], at) {
                Ok(_) => counts.items += 1,
                Err(StoreError::InvalidEvent(_) | StoreError::PayloadTooLarge(_)) => {
                    counts.items_skipped += 1;
                }
                Err(e) => {
                    return Err(format!(
                        "an item could not be written: {}",
                        store_detail(&e)
                    ));
                }
            }
        }
        let finished = LogEvent::RunFinished(RunFinished {
            stopped_by: None,
            run_id: run.run_id.clone(),
            outcome: run.outcome.clone(),
            reason: run.reason.clone(),
            token_usage: None,
            model_unavailable: None,
        });
        store
            .append_at(&plan.id, vec![finished], &run.finish_at)
            .map_err(|e| format!("run {} could not finish: {}", run.run_id, store_detail(&e)))?;
        counts.runs += 1;
    }
    if let Some(at) = &plan.archive_at {
        let archived = LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(Some(at.clone())),
            ..ThreadChanged::default()
        }));
        store
            .append_at(&plan.id, vec![archived], at)
            .map_err(|e| format!("the thread could not be archived: {}", store_detail(&e)))?;
    }
    Ok(counts)
}

/// Copy each attachment's file into the thread's blobs. One whose file is missing, not a plain
/// file or too big keeps its name and size without a file.
fn copy_attachments(
    store: &Store,
    plan: &ThreadPlan,
    list: &mut [ChatAttachment],
    files: &AttachmentFiles,
    counts: &mut Counts,
) {
    for attachment in list {
        let blob = files
            .read(&attachment.id)
            .and_then(|bytes| store.put_blob(&plan.id, &attachment.id, &bytes).ok());
        match blob {
            Some(blob) => {
                attachment.blob = Some(blob);
                counts.attachments_copied += 1;
            }
            None => counts.attachments_skipped += 1,
        }
    }
}
