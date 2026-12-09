//! What a bot's durable waits store (goat2-host-core `bot::waits`, `<dataDir>/bot-waits.json`):
//! the waits, the wakes still to deliver, their bounds and legacy identities, the file read and
//! written whole, and the texts a wait shows (its kind, its target without secrets, its wake).

use std::{fs, io::Write, path::Path};

use goat2_contracts::{BotId, ThreadId};
use goat2_host_kit::wait_probe::Fingerprint;
use serde::{Deserialize, Serialize};

use crate::api::WaitCondition;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WaitEntry {
    pub wait_id: String,
    pub bot_id: BotId,
    pub thread: ThreadId,
    pub worker: Option<ThreadId>,
    pub idem_key: Option<String>,
    pub condition: WaitCondition,
    pub label: Option<String>,
    pub created_at: String,
    pub expires_at: String,
    pub saw_text: bool,
    pub baseline: Option<Fingerprint>,
    pub process_start_id: Option<u64>,
    pub backoff_ms: u64,
    pub next_poll_at: String,
    pub last_error: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired_reason: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired_at: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingWake {
    pub wait_id: String,
    pub bot_id: BotId,
    pub thread: ThreadId,
    pub reason: String,
    pub kind: String,
    #[serde(default)]
    pub target: String,
    pub label: Option<String>,
    pub attempts: u32,
    pub next_attempt_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fired_at: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub legacy_identity: Option<LegacyWakeIdentity>,
}

/// Oversized legacy identity components are split into bounded strings so the displayed fields
/// can be truncated without changing the thread, bot or idempotency key used for delivery.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct LegacyWakeIdentity {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub wait_id: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bot_id: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub thread: Option<Vec<String>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<Vec<String>>,
}

pub fn split_bounded(mut value: &str, limit: usize) -> Vec<String> {
    let mut chunks = Vec::new();
    while !value.is_empty() {
        let mut end = value.len().min(limit);
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        chunks.push(value[..end].to_owned());
        value = &value[end..];
    }
    chunks
}

fn truncate_bytes(value: &mut String, limit: usize) {
    if value.len() > limit {
        let mut end = limit;
        while !value.is_char_boundary(end) {
            end -= 1;
        }
        value.truncate(end);
    }
}

pub fn normalize_legacy_wake(wake: &mut PendingWake) {
    let mut legacy = wake.legacy_identity.take().unwrap_or_default();
    for chunks in [
        &mut legacy.wait_id,
        &mut legacy.bot_id,
        &mut legacy.thread,
        &mut legacy.reason,
    ] {
        if let Some(parts) = chunks.take() {
            *chunks = Some(split_bounded(&parts.concat(), 512));
        }
    }
    if wake.wait_id.len() > 512 {
        if legacy.wait_id.is_none() {
            legacy.wait_id = Some(split_bounded(&wake.wait_id, 512));
        }
        truncate_bytes(&mut wake.wait_id, 512);
    }
    if wake.bot_id.as_str().len() > 512 {
        let mut value = wake.bot_id.as_str().to_owned();
        if legacy.bot_id.is_none() {
            legacy.bot_id = Some(split_bounded(&value, 512));
        }
        truncate_bytes(&mut value, 512);
        wake.bot_id = BotId::new(value);
    }
    if wake.thread.as_str().len() > 512 {
        let mut value = wake.thread.as_str().to_owned();
        if legacy.thread.is_none() {
            legacy.thread = Some(split_bounded(&value, 512));
        }
        truncate_bytes(&mut value, 512);
        wake.thread = ThreadId::new(value);
    }
    if wake.reason.len() > 512 {
        if legacy.reason.is_none() {
            legacy.reason = Some(split_bounded(&wake.reason, 512));
        }
        truncate_bytes(&mut wake.reason, 512);
    }
    truncate_bytes(&mut wake.kind, 512);
    truncate_bytes(&mut wake.next_attempt_at, 512);
    if chrono::DateTime::parse_from_rfc3339(&wake.next_attempt_at).is_err() {
        wake.next_attempt_at = "1970-01-01T00:00:00Z".into();
    }
    if let Some(at) = &mut wake.fired_at {
        truncate_bytes(at, 512);
        if chrono::DateTime::parse_from_rfc3339(at).is_err() {
            wake.fired_at = None;
        }
    }
    wake.target = wake.target.chars().take(160).collect();
    if let Some(label) = &mut wake.label {
        *label = label.chars().take(120).collect();
    }
    if legacy.wait_id.is_some()
        || legacy.bot_id.is_some()
        || legacy.thread.is_some()
        || legacy.reason.is_some()
    {
        wake.legacy_identity = Some(legacy);
    }
}

impl PendingWake {
    pub fn effective_wait_id(&self) -> String {
        self.legacy_identity
            .as_ref()
            .and_then(|v| v.wait_id.as_ref())
            .map_or_else(|| self.wait_id.clone(), |v| v.concat())
    }
    pub fn effective_bot_id(&self) -> BotId {
        self.legacy_identity
            .as_ref()
            .and_then(|v| v.bot_id.as_ref())
            .map_or_else(|| self.bot_id.clone(), |v| BotId::new(v.concat()))
    }
    pub fn effective_thread(&self) -> ThreadId {
        self.legacy_identity
            .as_ref()
            .and_then(|v| v.thread.as_ref())
            .map_or_else(|| self.thread.clone(), |v| ThreadId::new(v.concat()))
    }
    pub fn effective_reason(&self) -> String {
        self.legacy_identity
            .as_ref()
            .and_then(|v| v.reason.as_ref())
            .map_or_else(|| self.reason.clone(), |v| v.concat())
    }
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitsFile {
    version: u32,
    waits: Vec<WaitEntry>,
    pending_wakes: Vec<PendingWake>,
}

fn stored_strings_are_bounded(waits: &[WaitEntry], pending: &[PendingWake]) -> bool {
    let label_ok = |label: &Option<String>| label.as_ref().is_none_or(|s| s.chars().count() <= 120);
    let id_ok = |s: &str| s.len() <= 512;
    waits.iter().all(|wait| {
        let condition_ok = match &wait.condition {
            WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
                url.len() <= 2048 && !text.is_empty() && text.len() <= 1024
            }
            WaitCondition::FileExists { path }
            | WaitCondition::FileMissing { path }
            | WaitCondition::FileChanged { path } => path.len() <= 4096,
            WaitCondition::ProcessGone { .. } => true,
            WaitCondition::ThreadIdle { thread_id } => id_ok(thread_id.as_str()),
        };
        condition_ok
            && label_ok(&wait.label)
            && wait.baseline.as_ref().is_none_or(|fp| {
                fp.sha256.len() <= 64 && fp.kind.as_ref().is_none_or(|kind| kind.len() <= 32)
            })
            && wait
                .last_error
                .as_ref()
                .is_none_or(|s| s.chars().count() <= 200)
            && id_ok(&wait.wait_id)
            && id_ok(wait.bot_id.as_str())
            && id_ok(wait.thread.as_str())
            && wait.worker.as_ref().is_none_or(|id| id_ok(id.as_str()))
            && wait.idem_key.as_ref().is_none_or(|s| id_ok(s))
            && id_ok(&wait.created_at)
            && id_ok(&wait.expires_at)
            && id_ok(&wait.next_poll_at)
            && wait.fired_reason.as_ref().is_none_or(|s| id_ok(s))
            && wait.fired_at.as_ref().is_none_or(|s| id_ok(s))
    }) && pending.iter().all(|wake| {
        id_ok(&wake.wait_id)
            && id_ok(wake.bot_id.as_str())
            && id_ok(wake.thread.as_str())
            && id_ok(&wake.reason)
            && id_ok(&wake.kind)
            && id_ok(&wake.next_attempt_at)
            && wake.fired_at.as_ref().is_none_or(|s| id_ok(s))
            && wake.target.chars().count() <= 160
            && label_ok(&wake.label)
            && wake.legacy_identity.as_ref().is_none_or(|identity| {
                [
                    &identity.wait_id,
                    &identity.bot_id,
                    &identity.thread,
                    &identity.reason,
                ]
                .into_iter()
                .all(|parts| {
                    parts
                        .as_ref()
                        .is_none_or(|parts| parts.iter().all(|part| part.len() <= 512))
                })
            })
    })
}

/// Read `bot-waits.json`: its waits and the wakes still to deliver. A missing file is empty; a
/// file that is not version 1 is moved aside (`bot-waits.json.corrupt-<ms>`) and read as empty;
/// an oversized legacy wait is skipped and every pending wake is bounded ([normalize_legacy_wake]).
/// An I/O error reading it is an error, and the file stays where it is.
pub fn read_file(path: &Path) -> std::io::Result<(Vec<WaitEntry>, Vec<PendingWake>)> {
    let input = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok((Vec::new(), Vec::new()));
        }
        Err(e) => return Err(e),
    };
    let file = serde_json::from_reader::<_, WaitsFile>(std::io::BufReader::new(input));
    match file {
        Err(err) if err.is_io() => Err(std::io::Error::new(
            err.io_error_kind().unwrap_or(std::io::ErrorKind::Other),
            "failed to read bot waits",
        )),
        Ok(file) if file.version == 1 => {
            let mut waits = Vec::with_capacity(file.waits.len());
            for wait in file.waits {
                if stored_strings_are_bounded(std::slice::from_ref(&wait), &[]) {
                    waits.push(wait);
                } else {
                    let id: String = wait
                        .wait_id
                        .chars()
                        .filter(|c| !c.is_control())
                        .take(128)
                        .collect();
                    tracing::warn!(wait_id = %id, "skipping oversized legacy wait");
                }
            }
            let mut pending = file.pending_wakes;
            for wake in &mut pending {
                normalize_legacy_wake(wake);
            }
            Ok((waits, pending))
        }
        _ => {
            let suffix = chrono::Utc::now().timestamp_millis();
            fs::rename(
                path,
                path.with_file_name(format!("bot-waits.json.corrupt-{suffix}")),
            )?;
            tracing::warn!("invalid bot-waits.json moved aside");
            Ok((Vec::new(), Vec::new()))
        }
    }
}

/// Write `bot-waits.json` whole (a temp file, synced, then renamed). Refused, nothing written,
/// when a stored string is over its bound.
pub fn write_file(
    path: &Path,
    waits: &[WaitEntry],
    pending: &[PendingWake],
) -> std::io::Result<()> {
    if !stored_strings_are_bounded(waits, pending) {
        return Err(std::io::Error::new(
            std::io::ErrorKind::InvalidData,
            "bot wait data exceeds limits",
        ));
    }
    let file = WaitsFile {
        version: 1,
        waits: waits.to_vec(),
        pending_wakes: pending.to_vec(),
    };
    let bytes = serde_json::to_vec(&file)?;
    let tmp = path.with_file_name("bot-waits.json.tmp");
    let mut out = fs::File::create(&tmp)?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    // Waits out a reader that holds the file without delete sharing on Windows
    // (docs/design/windows-landmine-audit.md atomic-rename-loses-to-scanner).
    // A rename that still fails takes its temporary along; the old file stays.
    goat2_host_secrets::store::replace_file(&tmp, path).inspect_err(|_| {
        let _ = fs::remove_file(&tmp);
    })?;
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}

pub fn condition_kind(c: &WaitCondition) -> &'static str {
    match c {
        WaitCondition::UrlContains { .. } => "url_contains",
        WaitCondition::UrlMissing { .. } => "url_missing",
        WaitCondition::FileExists { .. } => "file_exists",
        WaitCondition::FileMissing { .. } => "file_missing",
        WaitCondition::FileChanged { .. } => "file_changed",
        WaitCondition::ProcessGone { .. } => "process_gone",
        WaitCondition::ThreadIdle { .. } => "thread_idle",
    }
}

pub fn target(c: &WaitCondition) -> String {
    match c {
        WaitCondition::UrlContains { url, .. } | WaitCondition::UrlMissing { url, .. } => {
            url::Url::parse(url)
                .map(|mut u| {
                    u.set_query(None);
                    u.set_fragment(None);
                    let _ = u.set_username("");
                    let _ = u.set_password(None);
                    u.to_string()
                })
                .unwrap_or_default()
        }
        WaitCondition::FileExists { path }
        | WaitCondition::FileMissing { path }
        | WaitCondition::FileChanged { path } => path.clone(),
        WaitCondition::ProcessGone { pid } => pid.to_string(),
        WaitCondition::ThreadIdle { thread_id } => thread_id.to_string(),
    }
}

pub fn pending_target(wake: &PendingWake) -> String {
    if matches!(wake.kind.as_str(), "url_contains" | "url_missing") {
        return url::Url::parse(&wake.target)
            .map(|mut url| {
                url.set_query(None);
                url.set_fragment(None);
                let _ = url.set_username("");
                let _ = url.set_password(None);
                url.to_string()
            })
            .unwrap_or_default();
    }
    wake.target.clone()
}

pub fn wake_message(wake: &PendingWake) -> String {
    let wait_id = wake.effective_wait_id();
    let id = if !wait_id.is_empty()
        && wait_id.len() <= 128
        && wait_id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    {
        wait_id
    } else {
        crate::util::stable_id(&[&wait_id])
    };
    let kind = match wake.kind.as_str() {
        "url_contains" | "url_missing" | "file_exists" | "file_missing" | "file_changed"
        | "process_gone" | "thread_idle" => wake.kind.as_str(),
        _ => "unknown",
    };
    let reason = match wake.reason.as_str() {
        "matched" | "expired" | "ssrf_blocked" => wake.reason.as_str(),
        _ => "unknown",
    };
    format!("Wait {id} ({kind}) ended: {reason}. Call bot.list_waits for details.")
}
