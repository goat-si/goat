//! What the importers of history recorded elsewhere share (GOAT 1, #5518, and Codex, #7315): one
//! imported thread as GOAT 2 lines, and the staging store it is built in.
//!
//! Imported threads are built in a staging store under `threads/.restore-staging-<importer>-<uuid>`
//! and then moved into the live store one by one with `ThreadStore::restore_from_staged_dir` (the
//! same atomic, crash-safe install a thread restore uses), so a thread appears whole or not at all.
//! A staging folder left by a crash is removed by the store's next start (`.restore-staging-*`).

use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use goat2_contracts::{
    BranchExecutionMode, BranchSwitched, ChatAttachment, DeliveredAs, DeliveryOutcome,
    InputAccepted, InputDelivered, ItemCompleted, LogEvent, RunAccepted, RunFinished, RunId,
    RunOutcome, RunStarted, ThreadChanged, ThreadCreated, ThreadId, TurnItem, TurnItemBody,
};
use goat2_thread_store::{Store, StoreError, StoreOptions};

/// Bytes of a message kept on `input.accepted` (a non-item line must stay under the store's
/// blob threshold). A longer message keeps its whole text on its `user_message` item, which the
/// store moves to a blob.
pub const INPUT_TEXT_MAX_BYTES: usize = 48 * 1024;

/// One finished run of an imported thread.
pub struct RunPlan {
    pub run_id: RunId,
    pub start_at: String,
    pub input: Option<InputAccepted>,
    pub items: Vec<(String, TurnItem)>,
    pub finish_at: String,
    pub outcome: RunOutcome,
    pub reason: Option<String>,
}

fn parse_time(text: &str) -> Option<DateTime<Utc>> {
    DateTime::parse_from_rfc3339(text)
        .ok()
        .map(|t| t.with_timezone(&Utc))
}

/// Line times of one thread: the source's own times, never before the previous line.
pub struct Clock {
    last: DateTime<Utc>,
}

impl Default for Clock {
    fn default() -> Self {
        Self {
            last: DateTime::UNIX_EPOCH,
        }
    }
}

impl Clock {
    /// The first of `candidates` that is a time, moved up to the previous line's time.
    pub fn at(&mut self, candidates: &[Option<&str>]) -> String {
        if let Some(t) = candidates.iter().flatten().find_map(|c| parse_time(c))
            && t > self.last
        {
            self.last = t;
        }
        self.last.to_rfc3339_opts(SecondsFormat::Millis, true)
    }
}

/// `text` cut to at most `max` bytes on a character boundary, and whether it was cut.
pub fn clamp_bytes(text: &str, max: usize) -> (String, bool) {
    if text.len() <= max {
        return (text.to_owned(), false);
    }
    (
        format!(
            "{}\u{2026}",
            goat2_host_kit::primitives::truncate_utf8_bytes(text, max)
        ),
        true,
    )
}

/// The attachments an item carries.
pub fn item_attachments(body: &TurnItemBody) -> Option<&Vec<ChatAttachment>> {
    match body {
        TurnItemBody::UserMessage { attachments, .. } => Some(attachments),
        TurnItemBody::AssistantMessage { attachments, .. } => attachments.as_ref(),
        _ => None,
    }
}

fn item_attachments_mut(body: &mut TurnItemBody) -> Option<&mut Vec<ChatAttachment>> {
    match body {
        TurnItemBody::UserMessage { attachments, .. } => Some(attachments),
        TurnItemBody::AssistantMessage { attachments, .. } => attachments.as_mut(),
        _ => None,
    }
}

/// What staged runs hold.
#[derive(Debug, Default, Clone, Copy)]
pub struct Counts {
    pub runs: u32,
    pub items: u32,
    pub items_skipped: u32,
    pub attachments_copied: u32,
    pub attachments_skipped: u32,
}

/// A store error as a problem line: no paths.
pub fn store_detail(e: &StoreError) -> String {
    match e {
        StoreError::Io(io) => format!("i/o error ({:?})", io.kind()),
        other => other.to_string(),
    }
}

/// The staging folder; removed when dropped.
pub struct StagingRoot(PathBuf);

impl StagingRoot {
    pub fn thread_dir(&self, id: &ThreadId) -> PathBuf {
        self.0.join("threads").join(id.as_str())
    }
}

impl Drop for StagingRoot {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The staging store. Fields drop in order: the store closes before its folder goes.
pub struct Staging {
    store: Store,
    root: StagingRoot,
}

impl Staging {
    /// A new staging store in the live data folder. `importer` is part of the folder's name.
    pub fn open(data_dir: &Path, importer: &str) -> Result<Self, String> {
        let path = data_dir.join("threads").join(format!(
            ".restore-staging-{importer}-{}",
            uuid::Uuid::new_v4()
        ));
        let root = StagingRoot(path.clone());
        // The live store syncs the whole staged folder before it publishes one.
        let (store, _) = Store::open(
            &path,
            StoreOptions {
                fsync: false,
                ..StoreOptions::default()
            },
        )
        .map_err(|e| format!("cannot prepare the import: {}", store_detail(&e)))?;
        Ok(Self { store, root })
    }

    /// Close the staging store (no file of a staged thread stays open) and keep its folder.
    pub fn close(self) -> Result<StagingRoot, String> {
        let Staging { store, root } = self;
        store
            .close()
            .map_err(|e| format!("cannot finish the import: {}", store_detail(&e)))?;
        Ok(root)
    }

    /// Start a staged thread that began at `created_at`.
    pub fn create(
        &self,
        id: &ThreadId,
        created: ThreadCreated,
        created_at: &str,
    ) -> Result<(), String> {
        self.store
            .create_thread_at(Some(id.clone()), created, created_at)
            .map(|_| ())
            .map_err(|e| format!("the thread could not be created: {}", store_detail(&e)))
    }

    /// Write one finished run. An item the store refuses is left out and counted; anything else
    /// fails the thread (its staged folder is never installed). `read_file` gives an attachment's
    /// bytes by id.
    pub fn run(
        &self,
        id: &ThreadId,
        run: &RunPlan,
        read_file: &dyn Fn(&str) -> Option<Vec<u8>>,
        counts: &mut Counts,
    ) -> Result<(), String> {
        let input_id = run.input.as_ref().map(|i| i.input_id.clone());
        let mut head = Vec::with_capacity(4);
        if let Some(input) = &run.input {
            let mut input = input.clone();
            self.copy_attachments(id, &mut input.attachments, read_file, counts);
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
        self.store
            .append_at(id, head, &run.start_at)
            .map_err(|e| format!("run {} could not start: {}", run.run_id, store_detail(&e)))?;
        for (at, item) in &run.items {
            let mut item = item.clone();
            if let Some(list) = item_attachments_mut(&mut item.body) {
                self.copy_attachments(id, list, read_file, counts);
            }
            let event = LogEvent::ItemCompleted(Box::new(ItemCompleted {
                run_id: run.run_id.clone(),
                item,
                engine_locator: None,
                blob: None,
                full_item: None,
            }));
            match self.store.append_at(id, vec![event], at) {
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
        self.store
            .append_at(id, vec![finished], &run.finish_at)
            .map_err(|e| format!("run {} could not finish: {}", run.run_id, store_detail(&e)))?;
        counts.runs += 1;
        Ok(())
    }

    /// Hand the conversation up to `head` to the first new engine session, for history no engine
    /// session can resume.
    pub fn carry_over(&self, id: &ThreadId, head: &RunId, at: &str) -> Result<(), String> {
        let event = LogEvent::BranchSwitched(Box::new(BranchSwitched {
            active_head_run_id: Some(head.clone()),
            previous_head_run_id: Some(head.clone()),
            rewound_before_run_id: None,
            execution_mode: BranchExecutionMode::ContextCarryover,
            engine_ref: None,
            restored_checkpoint_turn: None,
        }));
        self.store
            .append_at(id, vec![event], at)
            .map(|_| ())
            .map_err(|e| format!("the history could not be kept: {}", store_detail(&e)))
    }

    /// Archive the staged thread at `at`.
    pub fn archive(&self, id: &ThreadId, at: &str) -> Result<(), String> {
        let archived = LogEvent::ThreadChanged(Box::new(ThreadChanged {
            archived_at: Some(Some(at.to_owned())),
            ..ThreadChanged::default()
        }));
        self.store
            .append_at(id, vec![archived], at)
            .map(|_| ())
            .map_err(|e| format!("the thread could not be archived: {}", store_detail(&e)))
    }

    /// Copy each attachment's file into the thread's blobs. One whose file is missing, not a plain
    /// file or too big keeps its name and size without a file.
    fn copy_attachments(
        &self,
        id: &ThreadId,
        list: &mut [ChatAttachment],
        read_file: &dyn Fn(&str) -> Option<Vec<u8>>,
        counts: &mut Counts,
    ) {
        for attachment in list {
            let blob = read_file(&attachment.id)
                .and_then(|bytes| self.store.put_blob(id, &attachment.id, &bytes).ok());
            match blob {
                Some(blob) => {
                    attachment.blob = Some(blob);
                    counts.attachments_copied += 1;
                }
                None => counts.attachments_skipped += 1,
            }
        }
    }
}
