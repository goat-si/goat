//! What control runs did, kept in <data dir>/control-runs.json for control.status and control.undo. A file that cannot
//! be read stops control.run before it changes anything; it is never overwritten.

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

use goat2_contracts::MachineRef;
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{Refused, receipts_unavailable};
use crate::core::Host;

const FILE: &str = "control-runs.json";
const VERSION: u32 = 1;
const MAX_RUNS: usize = 128;

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum StepState {
    Applied,
    /// The setting already had this value.
    Unchanged,
    Failed,
    NotRun,
    /// It was sent, and no answer says whether it landed.
    Unknown,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ReceiptStep {
    pub id: String,
    pub control: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub machine: Option<MachineRef>,
    pub state: StepState,
    pub after: Value,
    /// The value before and the one read back. Only for settings agents may read.
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    pub before: Option<Value>,
    #[serde(default, with = "present", skip_serializing_if = "Option::is_none")]
    pub result: Option<Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
}

/// Keeps a value of null apart from no value.
mod present {
    use serde::{Deserialize, Deserializer, Serialize, Serializer};
    use serde_json::Value;

    pub fn serialize<S: Serializer>(value: &Option<Value>, s: S) -> Result<S::Ok, S::Error> {
        value.serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Option<Value>, D::Error> {
        Value::deserialize(d).map(Some)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Receipt {
    pub run_id: String,
    pub thread_id: String,
    pub plan_hash: String,
    pub started_at: String,
    pub steps: Vec<ReceiptStep>,
    /// The offer a person approved, or the lease that covered the run. None for a routine run.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub approval_id: Option<String>,
    /// The hash of the plan as the agent wrote it, before names became ids. A repeated call finds its receipt by it, also
    /// when the run deleted what the plan names.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub asked_hash: Option<String>,
    /// The lease the person opened with the same click.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lease_id: Option<String>,
    /// The run this one took back.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub undo_of: Option<String>,
}

impl Receipt {
    /// Whether a step landed or may have. Such a run is never sent again.
    pub fn did_something(&self) -> bool {
        (self.steps.iter())
            .any(|step| matches!(step.state, StepState::Applied | StepState::Unknown))
    }

    /// Whether the run is over: something landed, or every step was so already.
    pub fn is_settled(&self) -> bool {
        self.did_something() || (self.steps.iter()).all(|step| step.state == StepState::Unchanged)
    }
}

#[derive(Serialize, Deserialize)]
struct Saved {
    version: u32,
    runs: Vec<Receipt>,
}

pub(super) struct Unreadable;

pub(super) struct Store {
    path: PathBuf,
    /// Held while the file is read and written, so two runs never lose each other's receipt.
    file: Mutex<()>,
}

/// The store of this host's data dir.
pub(super) fn store(host: &Host) -> Arc<Store> {
    static STORES: OnceLock<Mutex<HashMap<PathBuf, Arc<Store>>>> = OnceLock::new();
    let path = host.options().data_dir.join(FILE);
    let stores = STORES.get_or_init(Mutex::default);
    let mut stores = stores.lock().unwrap_or_else(PoisonError::into_inner);
    let store = stores.entry(path.clone()).or_insert_with(|| {
        Arc::new(Store {
            path,
            file: Mutex::new(()),
        })
    });
    store.clone()
}

impl Store {
    fn read(&self) -> Result<Vec<Receipt>, Unreadable> {
        let bytes = match std::fs::read(&self.path) {
            Ok(bytes) => bytes,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(_) => return Err(Unreadable),
        };
        let saved: Saved = serde_json::from_slice(&bytes).map_err(|_| Unreadable)?;
        (saved.version == VERSION)
            .then_some(saved.runs)
            .ok_or(Unreadable)
    }

    /// Adds receipt, or replaces the one with its run id. The oldest go when there are too many.
    pub async fn save(self: &Arc<Self>, receipt: &Receipt) -> Result<(), Unreadable> {
        let (store, receipt) = (self.clone(), receipt.clone());
        let write = move || {
            let _file = store.file.lock().unwrap_or_else(PoisonError::into_inner);
            let mut runs = store.read()?;
            runs.retain(|run| run.run_id != receipt.run_id);
            runs.push(receipt);
            let extra = runs.len().saturating_sub(MAX_RUNS);
            runs.drain(..extra);
            let version = VERSION;
            let bytes = serde_json::to_vec(&Saved { version, runs }).map_err(|_| Unreadable)?;
            goat2_host_kit::durable_fs::write_file_atomic_with_mode(&store.path, &bytes, 0o600)
                .map_err(|_| Unreadable)
        };
        tokio::task::spawn_blocking(write)
            .await
            .map_err(|_| Unreadable)?
    }

    /// Every kept run, latest first.
    pub async fn all(self: &Arc<Self>) -> Result<Vec<Receipt>, Unreadable> {
        let store = self.clone();
        let read = move || {
            let _file = store.file.lock().unwrap_or_else(PoisonError::into_inner);
            let mut runs = store.read()?;
            runs.reverse();
            Ok(runs)
        };
        tokio::task::spawn_blocking(read)
            .await
            .map_err(|_| Unreadable)?
    }
}

/// Every kept run, latest first.
pub(super) async fn all(host: &Host) -> Result<Vec<Receipt>, Refused> {
    (store(host).all().await).map_err(|_| Box::new(receipts_unavailable().into()))
}

pub(super) async fn find(host: &Host, run_id: &str) -> Result<Option<Receipt>, Refused> {
    let mut all = all(host).await?;
    let found = all.iter().position(|receipt| receipt.run_id == run_id);
    Ok(found.map(|index| all.swap_remove(index)))
}
