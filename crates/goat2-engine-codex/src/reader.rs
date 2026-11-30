//! Items of threads no session runs for (the host's get_turn_item fallback, owner decision
//! ac9b0022). A short-lived `codex app-server` in the instance's home answers thread/items/read
//! without loading the thread (Codex reads the item from its own thread store), and the item is
//! projected and redacted as [crate::engine::CodexSession]'s read_item does
//! ([crate::engine::project_item_read]). Reading Codex's storage directly was ruled out: it is a
//! private, versioned SQLite store a running Codex writes.
//!
//! A reader serves one provider instance at a time, one read after another. It stays up
//! [READER_IDLE] after its last read for the next expand, at most [MAX_READERS] at once (the least
//! recently used idle one goes first), and its process group is killed when it goes, when the
//! instance's settings change, or when the factory is dropped. It gets no GOAT MCP endpoint:
//! nothing runs in it.

use std::collections::HashMap;
use std::sync::{Arc, Weak};
use std::time::Duration;

use goat2_contracts::TurnItem;
use goat2_engine_api::{EngineError, ItemRead, ProviderTarget};
use serde_json::{Value, json};
use tokio::time::Instant;

use crate::auth::Codex;
use crate::engine::{CodexEngineOptions, instance_layout, project_item_read};
use crate::home_layout::Redactor;
use crate::output::OutputRedaction;
use crate::transport::CallError;

/// How long a reader stays up after its last read (lane E: about 30 s).
pub const READER_IDLE: Duration = Duration::from_secs(30);
/// Most readers kept at once, over all instances.
pub const MAX_READERS: usize = 4;

/// The factory's readers, by provider instance.
#[derive(Default)]
pub struct Readers {
    slots: std::sync::Mutex<HashMap<String, Arc<tokio::sync::Mutex<Slot>>>>,
}

#[derive(Default)]
struct Slot {
    reader: Option<Reader>,
}

struct Reader {
    codex: Codex,
    /// The settings it was opened with: a reader for other settings is not reused.
    target: ProviderTarget,
    last_used: Instant,
}

impl Readers {
    fn slot(&self, instance: &str) -> Arc<tokio::sync::Mutex<Slot>> {
        let mut slots = self.slots.lock().expect("readers");
        slots.entry(instance.to_string()).or_default().clone()
    }

    fn all(&self) -> Vec<(String, Arc<tokio::sync::Mutex<Slot>>)> {
        let slots = self.slots.lock().expect("readers");
        slots.iter().map(|(k, v)| (k.clone(), v.clone())).collect()
    }

    /// One item through the instance's reader, opened when there is none.
    pub(crate) async fn read(
        self: &Arc<Self>,
        options: &CodexEngineOptions,
        target: &ProviderTarget,
        read: ItemRead,
    ) -> Result<TurnItem, EngineError> {
        let instance = target.instance_id.as_str().to_string();
        let layout = instance_layout(options, Some(target));
        let redact = Redactor::for_layout(layout.as_ref());
        let slot = self.slot(&instance);
        let mut guard = slot.lock().await;
        if guard.reader.as_ref().is_some_and(|r| r.target != *target)
            && let Some(old) = guard.reader.take()
        {
            old.codex.close().await;
        }
        if guard.reader.is_none() {
            self.make_room(&instance).await;
            let codex = Codex::open(options, target).await.map_err(|_| {
                EngineError::Unavailable("Codex could not start to read this item".into())
            })?;
            guard.reader = Some(Reader {
                codex,
                target: target.clone(),
                last_used: Instant::now(),
            });
        }
        let reader = guard.reader.as_mut().expect("opened above");
        // One item of one turn (schema codex-0.167.0 v2/ThreadItemsReadParams.json), with the
        // transport's deadline for it, as the live session asks.
        let answer = reader
            .codex
            .conn
            .request_value(
                "thread/items/read",
                &json!({
                    "threadId": read.engine_ref.id,
                    "turnId": read.locator.turn_id,
                    "itemIds": [read.locator.item_id],
                }),
            )
            .await;
        reader.last_used = Instant::now();
        let result: Value = match answer {
            Ok(result) => result,
            Err(error) => {
                // A reader whose process went away or stopped answering is not kept.
                if matches!(error, CallError::Closed | CallError::Deadline { .. })
                    && let Some(gone) = guard.reader.take()
                {
                    gone.codex.close().await;
                }
                return Err(EngineError::Transport(
                    redact.diagnostic(&error.to_string()),
                ));
            }
        };
        drop(guard);
        self.close_when_idle(instance, options.reader_idle);
        // No GOAT MCP token ran in this process; the instance's private home is still kept out.
        let output_redaction = OutputRedaction::new("", redact.needles());
        project_item_read(
            &result,
            &read.locator,
            &read.thread_id,
            &read.engine_ref.id,
            read.cwd.as_deref(),
            &output_redaction,
            &redact,
        )
    }

    /// Below [MAX_READERS] before another instance's reader opens: the least recently used idle
    /// reader goes (a reader in the middle of a read is left).
    async fn make_room(&self, opening: &str) {
        let mut open = Vec::new();
        for (instance, slot) in self.all() {
            if instance == opening {
                continue;
            }
            if let Ok(guard) = slot.clone().try_lock_owned()
                && let Some(reader) = &guard.reader
            {
                open.push((reader.last_used, guard));
            }
        }
        if open.len() < MAX_READERS {
            return;
        }
        open.sort_by_key(|(used, _)| *used);
        let (_, mut oldest) = open.swap_remove(0);
        drop(open);
        if let Some(reader) = oldest.reader.take() {
            reader.codex.close().await;
        }
    }

    /// After `idle`, the instance's reader goes unless it read again meanwhile. The timer holds
    /// the readers weakly: a dropped factory ends them at once.
    fn close_when_idle(self: &Arc<Self>, instance: String, idle: Duration) {
        let readers: Weak<Self> = Arc::downgrade(self);
        tokio::spawn(async move {
            tokio::time::sleep(idle).await;
            let Some(readers) = readers.upgrade() else {
                return;
            };
            let slot = readers.slot(&instance);
            drop(readers);
            // Busy: that read arms its own timer.
            let Ok(mut guard) = slot.try_lock_owned() else {
                return;
            };
            if guard
                .reader
                .as_ref()
                .is_some_and(|r| r.last_used.elapsed() >= idle)
                && let Some(reader) = guard.reader.take()
            {
                reader.codex.close().await;
            }
        });
    }

    /// The process groups of the readers kept now (tests check they go).
    pub fn process_groups(&self) -> Vec<u32> {
        self.all()
            .into_iter()
            .filter_map(|(_, slot)| {
                let guard = slot.try_lock().ok()?;
                guard.reader.as_ref().map(|r| r.codex.pgid())
            })
            .collect()
    }
}
