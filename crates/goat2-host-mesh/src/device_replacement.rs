//! A person's request that this computer takes the place of another one (#7089). The request is kept
//! in one private file, so it survives a restart between signing in, joining the fleet and the move
//! of the Hub. The account routes write it, the Hub coordinator carries it out.
//!
//! The file names machines, never a secret, and confers no authority. Whether the Hub may move is
//! still decided by the control record and its leader.
use std::io;
use std::path::Path;
use std::sync::{Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use goat2_host_kit::durable_fs::{read_confined_utf8_file, write_file_atomic_with_mode};
use serde::{Deserialize, Serialize};

pub const FILE: &str = "device-replacement-intent.json";
/// How long a request may start a Hub move.
pub const TTL_MS: u64 = 30 * 60 * 1000;
pub const EXPIRED: &str = "The device replacement took too long. Start it again.";
pub const MOVE_CONTINUES: &str =
    "The Hub may already be moving to this computer. That move can still finish.";

const VERSION: u32 = 1;
const MAX_FILE_BYTES: usize = 16 * 1024;
const MAX_ID_CHARS: usize = 256;
const MAX_ERROR_CHARS: usize = 512;
/// A new computer may still correct its clock after the request was saved.
const CLOCK_SKEW_MS: u64 = 5 * 60 * 1000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Phase {
    /// Saved. This computer has not reached the fleet yet.
    Armed,
    /// Joining the fleet's Hub, or waiting until the Hub may move.
    EnrollingHub,
    /// The Hub copies its bots to this computer.
    ReplicatingCopy,
    /// The copy is verified and the Hub is moving.
    SwitchingHub,
    Completed,
    Failed,
    Cancelled,
}

impl Phase {
    pub fn is_terminal(self) -> bool {
        matches!(self, Self::Completed | Self::Failed | Self::Cancelled)
    }

    /// The Hub may already be moving here, and only the control record decides how that ends.
    pub fn is_moving(self) -> bool {
        matches!(self, Self::ReplicatingCopy | Self::SwitchingHub)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct DeviceReplacementIntent {
    pub version: u32,
    pub operation_id: String,
    /// This computer.
    pub target_node_id: String,
    pub prefer_make_hub: bool,
    /// The computer the person wants to retire.
    pub replacing_node_id: Option<String>,
    /// The only computer the Hub may be taken from. None allows any.
    pub expected_previous_hub_node_id: Option<String>,
    pub created_at_ms: u64,
    pub expires_at_ms: u64,
    pub phase: Phase,
    pub last_error: Option<String>,
}

impl DeviceReplacementIntent {
    pub fn is_expired(&self, now_ms: u64) -> bool {
        now_ms >= self.expires_at_ms || self.created_at_ms > now_ms.saturating_add(CLOCK_SKEW_MS)
    }

    pub fn is_active(&self, now_ms: u64) -> bool {
        !self.phase.is_terminal() && !self.is_expired(now_ms)
    }

    pub fn may_take_hub_from(&self, owner: &str) -> bool {
        self.expected_previous_hub_node_id
            .as_deref()
            .is_none_or(|id| id == owner)
    }

    fn valid(&self) -> bool {
        self.version == VERSION
            && uuid::Uuid::parse_str(&self.operation_id).is_ok()
            && id_ok(&self.target_node_id)
            && [&self.replacing_node_id, &self.expected_previous_hub_node_id]
                .into_iter()
                .flatten()
                .all(|id| id_ok(id) && *id != self.target_node_id)
            && self
                .expires_at_ms
                .checked_sub(self.created_at_ms)
                .is_some_and(|ttl| ttl <= TTL_MS)
    }
}

/// What the person asked for.
#[derive(Debug, Clone, Default)]
pub struct Request {
    pub target_node_id: String,
    pub prefer_make_hub: bool,
    pub replacing_node_id: Option<String>,
    pub expected_previous_hub_node_id: Option<String>,
}

/// The Hub's name for a computer's own main bot. It stays the same wherever the Hub goes, and a
/// computer's bots are only in the Hub when this one is.
pub fn main_bot_key(node_id: &str) -> String {
    goat2_control::state::pool_member_key(node_id, "goat")
}

fn id_ok(id: &str) -> bool {
    !id.is_empty()
        && id.trim() == id
        && id.chars().count() <= MAX_ID_CHARS
        && !id.chars().any(char::is_control)
}

pub fn now_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

/// Every change reads the file and writes it back under this lock. One process owns a data folder.
fn exclusive() -> MutexGuard<'static, ()> {
    static WRITES: Mutex<()> = Mutex::new(());
    WRITES.lock().unwrap_or_else(|p| p.into_inner())
}

/// The saved request, finished or not. An unreadable or foreign file is an InvalidData error.
pub fn load(data_dir: &Path) -> io::Result<Option<DeviceReplacementIntent>> {
    // The person may keep the data folder behind a link. The file itself must not be one.
    let raw = match std::fs::canonicalize(data_dir)
        .and_then(|dir| read_confined_utf8_file(&dir, FILE, MAX_FILE_BYTES))
    {
        Ok(raw) => raw,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e),
    };
    serde_json::from_str::<DeviceReplacementIntent>(&raw)
        .ok()
        .filter(DeviceReplacementIntent::valid)
        .map(Some)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "invalid device replacement"))
}

fn save(data_dir: &Path, intent: &DeviceReplacementIntent) -> io::Result<()> {
    let bytes = serde_json::to_vec(intent)?;
    write_file_atomic_with_mode(&data_dir.join(FILE), &bytes, 0o600)
}

/// Save a new request in place of any earlier one. InvalidInput names a request that cannot be met.
pub fn arm(data_dir: &Path, request: Request, now_ms: u64) -> io::Result<DeviceReplacementIntent> {
    let intent = DeviceReplacementIntent {
        version: VERSION,
        operation_id: uuid::Uuid::new_v4().to_string(),
        target_node_id: request.target_node_id,
        prefer_make_hub: request.prefer_make_hub,
        // Replacing one computer never takes the Hub from another one unless the person named it.
        expected_previous_hub_node_id: request
            .expected_previous_hub_node_id
            .or_else(|| request.replacing_node_id.clone()),
        replacing_node_id: request.replacing_node_id,
        created_at_ms: now_ms,
        expires_at_ms: now_ms.saturating_add(TTL_MS),
        phase: Phase::Armed,
        last_error: None,
    };
    if !intent.valid() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "The computer to replace must be another computer.",
        ));
    }
    let _writes = exclusive();
    save(data_dir, &intent)?;
    Ok(intent)
}

/// Record progress of this very request. False when a newer request, a cancellation or an end state
/// came first, so the caller must not act for it any more.
pub fn advance(
    data_dir: &Path,
    operation_id: &str,
    phase: Phase,
    last_error: Option<&str>,
) -> io::Result<bool> {
    let _writes = exclusive();
    let Some(mut intent) = load(data_dir)? else {
        return Ok(false);
    };
    if intent.operation_id != operation_id || intent.phase.is_terminal() {
        return Ok(false);
    }
    let last_error = last_error.map(|e| e.chars().take(MAX_ERROR_CHARS).collect::<String>());
    if intent.phase != phase || intent.last_error != last_error {
        intent.phase = phase;
        intent.last_error = last_error;
        save(data_dir, &intent)?;
    }
    Ok(true)
}

/// Withdraw the request and answer it as it was before. A finished one stays as it is. This never
/// touches the control record: a move the Hub already accepted ends there.
pub fn cancel(data_dir: &Path) -> io::Result<Option<DeviceReplacementIntent>> {
    let _writes = exclusive();
    let before = match load(data_dir) {
        Ok(before) => before,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::InvalidData | io::ErrorKind::InvalidInput
            ) =>
        {
            // Nothing can act on an unreadable request, and the next one replaces it.
            std::fs::remove_file(data_dir.join(FILE))?;
            None
        }
        Err(e) => return Err(e),
    };
    if let Some(intent) = before.as_ref().filter(|i| !i.phase.is_terminal()) {
        save(
            data_dir,
            &DeviceReplacementIntent {
                phase: Phase::Cancelled,
                last_error: intent.phase.is_moving().then(|| MOVE_CONTINUES.into()),
                ..intent.clone()
            },
        )?;
    }
    Ok(before)
}

#[cfg(test)]
#[path = "device_replacement_tests.rs"]
mod tests;
