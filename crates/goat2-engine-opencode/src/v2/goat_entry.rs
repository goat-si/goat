//! Serialized writes to the server's GOAT instructions entry.

use std::{
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use serde_json::json;
use tokio::sync::Mutex;

use crate::runtime::http::{Http, Request};

const WITHDRAW: Duration = Duration::from_secs(10);
const SETTLE: Duration = Duration::from_secs(1);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum EntryError {
    MissingEndpoint,
    Transport,
    Timeout,
}

pub(super) struct GoatEntry {
    http: Http,
    path: String,
    serial: Mutex<()>,
    abandoned: Arc<AtomicBool>,
}

struct MarkAbandoned {
    value: Arc<AtomicBool>,
    armed: bool,
}

impl Drop for MarkAbandoned {
    fn drop(&mut self) {
        if self.armed {
            self.value.store(true, Ordering::SeqCst);
        }
    }
}

impl GoatEntry {
    /// Path and write semantics from `apps/engine-helper/src/engines/opencode2/goatEntry.ts:39-64`.
    pub(super) fn new(http: Http, session_id: &str) -> Result<Self, EntryError> {
        let mut target = url::Url::parse("http://localhost").map_err(|_| EntryError::Transport)?;
        target
            .path_segments_mut()
            .map_err(|_| EntryError::Transport)?
            .clear()
            .extend([
                "api",
                "experimental",
                "session",
                session_id,
                "instructions",
                "entries",
                "goat",
            ]);
        Ok(Self {
            http,
            path: target.path().to_owned(),
            serial: Mutex::new(()),
            abandoned: Arc::new(AtomicBool::new(false)),
        })
    }

    /// A cancelled request may still arrive at the server; remember it for the next withdrawal.
    pub(super) async fn write(&self, value: &str) -> Result<(), EntryError> {
        let _lock = self.serial.lock().await;
        let mut abandoned = MarkAbandoned {
            value: self.abandoned.clone(),
            armed: true,
        };
        let reply = self
            .http
            .send(Request::put(&self.path).json(json!({"value":value})))
            .await;
        abandoned.armed = false;
        let reply = reply.map_err(|_| EntryError::Transport)?;
        if reply.status == 204 {
            return Ok(());
        }
        if [405, 501].contains(&reply.status) {
            return Err(EntryError::MissingEndpoint);
        }
        if reply.status == 404 {
            let tagged = reply
                .json()
                .ok()
                .is_some_and(|value| value.get("_tag").is_some());
            if !tagged {
                return Err(EntryError::MissingEndpoint);
            }
        }
        Err(EntryError::Transport)
    }

    /// Port of `apps/engine-helper/src/engines/opencode2/goatEntry.ts:66-76`.
    pub(super) async fn replace(&self, value: &str) -> Result<(), EntryError> {
        tokio::time::timeout(WITHDRAW, async {
            self.write(value).await.map_err(|_| EntryError::Transport)?;
            if self.abandoned.load(Ordering::SeqCst) {
                tokio::time::sleep(SETTLE).await;
                self.write(value).await.map_err(|_| EntryError::Transport)?;
                self.abandoned.store(false, Ordering::SeqCst);
            }
            Ok(())
        })
        .await
        .map_err(|_| EntryError::Timeout)?
    }
}

#[cfg(test)]
#[path = "goat_entry_tests.rs"]
mod tests;
