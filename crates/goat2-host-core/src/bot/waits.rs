//! Helpers for durable bot waits.

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn corrupt_file_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        fs::write(&path, b"invalid").unwrap();
        let state = load(&path).unwrap();
        assert!(state.entries.is_empty());
        assert!(!path.exists());
        assert!(fs::read_dir(dir.path()).unwrap().any(|entry| {
            entry
                .unwrap()
                .file_name()
                .to_string_lossy()
                .starts_with("bot-waits.json.corrupt-")
        }));
    }

    #[test]
    fn empty_state_round_trips() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        save(&path, &WaitsState::default()).unwrap();
        let state = load(&path).unwrap();
        assert!(state.loaded);
        assert!(state.entries.is_empty());
        assert!(state.pending.is_empty());
    }

    #[test]
    fn wrong_version_is_moved_aside() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("bot-waits.json");
        fs::write(&path, br#"{"version":2,"waits":[],"pendingWakes":[]}"#).unwrap();
        let state = load(&path).unwrap();
        assert!(state.entries.is_empty());
        assert!(!path.exists());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn proc_stat_name_can_contain_parentheses_and_spaces() {
        let stat = "123 (a ) strange name) S 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 987 20";
        assert_eq!(parse_proc_start_id(stat), Some(987));
        assert_eq!(parse_proc_start_id("123 (broken"), None);
    }

    #[test]
    fn reused_pid_is_gone() {
        assert!(process_is_gone(Some(123), Some(456)));
        assert!(process_is_gone(Some(123), None));
        assert!(!process_is_gone(Some(123), Some(123)));
    }

    #[test]
    fn validates_ttl_and_text() {
        assert!(validate_ttl(Some(59)).is_err());
        assert!(validate_ttl(Some(168 * 3600 + 1)).is_err());
        assert_eq!(validate_ttl(None).unwrap(), 24 * 3600);
        assert!(validate_text("").is_err());
        assert!(validate_text(&"x".repeat(1025)).is_err());
        assert!(validate_text("ok").is_ok());
    }

    #[test]
    fn file_validation_denies_secrets_and_relative_paths() {
        let dir = tempfile::tempdir().unwrap();
        fs::create_dir(dir.path().join("secrets")).unwrap();
        assert!(validate_file_path(Path::new("relative"), dir.path()).is_err());
        assert!(validate_file_path(&dir.path().join("secrets/key"), dir.path()).is_err());
        assert!(validate_file_path(&dir.path().join("normal"), dir.path()).is_ok());
        if let Some(home) = std::env::var_os("HOME") {
            assert!(validate_file_path(&Path::new(&home).join(".ssh/id_rsa"), dir.path()).is_err());
        }
    }
}
use std::{fs, io::Write, path::Path};

use goat2_contracts::{BotId, BotProfile, ThreadId};
use serde::{Deserialize, Serialize};

use crate::{
    api::{Caller, ErrorCode, SurfaceResult, WaitCondition},
    core::Host,
};

struct WaitCaller {
    bot: BotProfile,
    thread: ThreadId,
    worker: Option<ThreadId>,
}

#[allow(clippy::result_large_err)] // The caller API returns the shared surface envelope.
fn resolve_caller(host: &Host, caller: &Caller) -> Result<WaitCaller, SurfaceResult> {
    let thread = caller.thread_id.clone();
    let (bot, worker) = if let Some(bot) = super::registry::bot_of_thread(host, &thread) {
        (bot, None)
    } else {
        let bot = host.store().card(&thread).and_then(|card| {
            super::watchdog::worker_bot(host, &card)
                .and_then(|(id, _)| host.bot(&id))
                .or_else(|| {
                    super::routing::parent_thread_id(host, &card)
                        .and_then(|parent| super::registry::bot_of_thread(host, &parent))
                        .filter(|bot| bot.archived_at.is_some())
                })
        });
        let Some(bot) = bot else {
            return Err(SurfaceResult::err(
                ErrorCode::PermissionDenied,
                "not_a_bot",
                "only a bot or its worker may use waits",
                false,
            ));
        };
        (bot, Some(thread.clone()))
    };
    if bot.archived_at.is_some() {
        return Err(SurfaceResult::err(
            ErrorCode::PermissionDenied,
            "not_allowed",
            "bot is archived",
            false,
        ));
    }
    Ok(WaitCaller {
        bot,
        thread,
        worker,
    })
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Fingerprint {
    exists: bool,
    len: u64,
    mtime_ns: Option<u128>,
    sha256: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct WaitEntry {
    wait_id: String,
    bot_id: BotId,
    thread: ThreadId,
    worker: Option<ThreadId>,
    idem_key: Option<String>,
    condition: WaitCondition,
    label: Option<String>,
    created_at: String,
    expires_at: String,
    saw_text: bool,
    baseline: Option<Fingerprint>,
    process_start_id: Option<u64>,
    backoff_ms: u64,
    next_poll_at: String,
    last_error: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PendingWake {
    wait_id: String,
    bot_id: BotId,
    thread: ThreadId,
    reason: String,
    kind: String,
    label: Option<String>,
    attempts: u32,
    next_attempt_at: String,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct WaitsFile {
    version: u32,
    waits: Vec<WaitEntry>,
    pending_wakes: Vec<PendingWake>,
}

#[derive(Debug, Clone, Default)]
pub(crate) struct WaitsState {
    entries: Vec<WaitEntry>,
    pending: Vec<PendingWake>,
    loaded: bool,
    #[cfg(test)]
    allow_loopback: bool,
    #[cfg(test)]
    race_hook: Option<fn(&Host)>,
    #[cfg(test)]
    fence_refused: bool,
}

#[allow(clippy::needless_update)] // Test-only state fields need the default update.
fn load(path: &Path) -> std::io::Result<WaitsState> {
    let data = match fs::read(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(WaitsState {
                loaded: true,
                ..Default::default()
            });
        }
        Err(e) => return Err(e),
    };
    let file = serde_json::from_slice::<WaitsFile>(&data);
    match file {
        Ok(file) if file.version == 1 => Ok(WaitsState {
            entries: file.waits,
            pending: file.pending_wakes,
            loaded: true,
            ..Default::default()
        }),
        _ => {
            let suffix = chrono::Utc::now().timestamp_millis();
            fs::rename(
                path,
                path.with_file_name(format!("bot-waits.json.corrupt-{suffix}")),
            )?;
            tracing::warn!("invalid bot-waits.json moved aside");
            Ok(WaitsState {
                loaded: true,
                ..Default::default()
            })
        }
    }
}

fn save(path: &Path, state: &WaitsState) -> std::io::Result<()> {
    let file = WaitsFile {
        version: 1,
        waits: state.entries.clone(),
        pending_wakes: state.pending.clone(),
    };
    let bytes = serde_json::to_vec(&file)?;
    let tmp = path.with_file_name("bot-waits.json.tmp");
    let mut out = fs::File::create(&tmp)?;
    out.write_all(&bytes)?;
    out.sync_all()?;
    fs::rename(&tmp, path)?;
    #[cfg(unix)]
    fs::File::open(path.parent().unwrap_or(Path::new(".")))?.sync_all()?;
    Ok(())
}

pub(crate) fn start(host: &Host) {
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    if !state.loaded {
        match load(&host.options().data_dir.join("bot-waits.json")) {
            Ok(loaded) => *state = loaded,
            Err(err) => tracing::warn!(%err, "bot waits could not be loaded"),
        }
    }
    drop(state);
    let host = host.clone();
    let tracked = host.clone();
    let task = tokio::spawn(async move {
        let mut interval = tokio::time::interval(std::time::Duration::from_millis(LOCAL_POLL_MS));
        loop {
            interval.tick().await;
            tick_once(&host, chrono::Utc::now()).await;
        }
    });
    tracked.track(&task);
}

pub(crate) fn flush(host: &Host) {
    let state = host.inner.bot.waits.lock().expect("waits lock");
    if state.loaded
        && let Err(err) = save(&host.options().data_dir.join("bot-waits.json"), &state)
    {
        tracing::warn!(%err, "bot waits could not be saved");
    }
}

pub(crate) fn active_wait_count(host: &Host, bot: &BotId) -> usize {
    host.inner
        .bot
        .waits
        .lock()
        .expect("waits lock")
        .entries
        .iter()
        .filter(|entry| &entry.bot_id == bot)
        .count()
}

// A Linux process name is parenthesized and may itself contain `)` and spaces. Fields after the
// final closing parenthesis begin with field 3 (state); starttime is field 22.
#[cfg(any(target_os = "linux", test))]
#[allow(dead_code)]
fn parse_proc_start_id(stat: &str) -> Option<u64> {
    let (_, fields) = stat.rsplit_once(')')?;
    fields.split_whitespace().nth(19)?.parse().ok()
}

#[allow(dead_code)]
fn process_is_gone(recorded: Option<u64>, current: Option<u64>) -> bool {
    recorded != current || current.is_none()
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_ttl(ttl: Option<u64>) -> Result<u64, &'static str> {
    let ttl = ttl.unwrap_or(24 * 3600);
    if (60..=168 * 3600).contains(&ttl) {
        Ok(ttl)
    } else {
        Err("ttlSeconds must be between 60 and 604800")
    }
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_text(text: &str) -> Result<(), &'static str> {
    if text.is_empty() || text.len() > 1024 {
        Err("text must contain 1 to 1024 bytes")
    } else {
        Ok(())
    }
}

// Resolve symlinks in the nearest existing ancestor and normalize the remaining path.
#[allow(dead_code)] // Used when wait registration is wired.
fn resolve_path(path: &Path) -> std::io::Result<std::path::PathBuf> {
    use std::path::Component;
    let mut ancestor = path;
    let mut tail = Vec::new();
    let mut resolved = loop {
        match fs::canonicalize(ancestor) {
            Ok(path) => break path,
            Err(err) if err.kind() == std::io::ErrorKind::NotFound => {
                let name = ancestor.file_name().ok_or(err)?;
                tail.push(name.to_os_string());
                ancestor = ancestor
                    .parent()
                    .ok_or_else(|| std::io::Error::other("no existing ancestor"))?;
            }
            Err(err) => return Err(err),
        }
    };
    for part in tail.iter().rev() {
        for component in Path::new(part).components() {
            match component {
                Component::Normal(name) => resolved.push(name),
                Component::ParentDir => {
                    resolved.pop();
                }
                Component::CurDir => {}
                _ => return Err(std::io::Error::other("invalid path component")),
            }
        }
    }
    Ok(resolved)
}

#[allow(dead_code)] // Used when wait registration is wired.
fn validate_file_path(path: &Path, data_dir: &Path) -> Result<(), &'static str> {
    if !path.is_absolute() {
        return Err("path must be absolute");
    }
    let resolved = resolve_path(path).map_err(|_| "path cannot be resolved")?;
    let mut denied = vec![data_dir.join("secrets")];
    let home = std::env::var_os("HOME").ok_or("home directory unavailable")?;
    let home = Path::new(&home);
    denied.extend([
        home.join(".ssh"),
        home.join(".aws"),
        home.join(".gnupg"),
        home.join("Library/Keychains"),
    ]);
    for root in denied {
        let root = resolve_path(&root).map_err(|_| "protected path cannot be resolved")?;
        if resolved.starts_with(root) {
            return Err("protected path");
        }
    }
    Ok(())
}

#[cfg(target_os = "linux")]
fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    match fs::read_to_string(format!("/proc/{pid}/stat")) {
        Ok(stat) => parse_proc_start_id(&stat)
            .map(Some)
            .ok_or_else(|| std::io::Error::other("invalid process stat")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

#[cfg(target_os = "macos")]
fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    let mut info: libc::proc_bsdinfo = unsafe { std::mem::zeroed() };
    let size = std::mem::size_of::<libc::proc_bsdinfo>();
    let n = unsafe {
        libc::proc_pidinfo(
            pid as i32,
            libc::PROC_PIDTBSDINFO,
            0,
            (&mut info as *mut libc::proc_bsdinfo).cast(),
            size as i32,
        )
    };
    if n as usize == size {
        return Ok(Some(
            info.pbi_start_tvsec
                .saturating_mul(1_000_000)
                .saturating_add(info.pbi_start_tvusec),
        ));
    }
    let e = std::io::Error::last_os_error();
    if e.raw_os_error() == Some(libc::ESRCH) {
        Ok(None)
    } else {
        Err(e)
    }
}

#[cfg(target_os = "windows")]
fn process_start(pid: u32) -> std::io::Result<Option<u64>> {
    use windows_sys::Win32::Foundation::{
        CloseHandle, ERROR_INVALID_PARAMETER, FILETIME, GetLastError,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };
    let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
    if handle.is_null() {
        return if unsafe { GetLastError() } == ERROR_INVALID_PARAMETER {
            Ok(None)
        } else {
            Err(std::io::Error::last_os_error())
        };
    }
    let mut created = FILETIME {
        dwLowDateTime: 0,
        dwHighDateTime: 0,
    };
    let mut exit = created;
    let mut kernel = created;
    let mut user = created;
    let ok = unsafe { GetProcessTimes(handle, &mut created, &mut exit, &mut kernel, &mut user) };
    let err = std::io::Error::last_os_error();
    unsafe {
        CloseHandle(handle);
    }
    if ok == 0 {
        Err(err)
    } else {
        Ok(Some(
            (u64::from(created.dwHighDateTime) << 32) | u64::from(created.dwLowDateTime),
        ))
    }
}

#[cfg(not(any(target_os = "linux", target_os = "macos", target_os = "windows")))]
fn process_start(_pid: u32) -> std::io::Result<Option<u64>> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "process watching is unsupported",
    ))
}

#[derive(Default)]
struct ProbeResult {
    satisfied: bool,
    saw_text: Option<bool>,
    fingerprint: Option<Fingerprint>,
    start_id: Option<u64>,
    error: Option<String>,
    blocked: Option<String>,
}

fn fingerprint(path: &Path) -> std::io::Result<Fingerprint> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = match fs::File::open(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Ok(Fingerprint {
                exists: false,
                len: 0,
                mtime_ns: None,
                sha256: String::new(),
            });
        }
        Err(e) => return Err(e),
    };
    let metadata = file.metadata()?;
    let mtime_ns = metadata
        .modified()
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map(|d| d.as_nanos());
    let mut data = Vec::new();
    std::io::Read::by_ref(&mut file)
        .take(65536)
        .read_to_end(&mut data)?;
    Ok(Fingerprint {
        exists: true,
        len: metadata.len(),
        mtime_ns,
        sha256: format!("{:x}", Sha256::digest(&data)),
    })
}

async fn probe(
    host: &Host,
    policy: super::waits_ssrf::SsrfPolicy,
    condition: &WaitCondition,
    caller: &ThreadId,
) -> ProbeResult {
    use super::waits_ssrf::FetchOutcome;
    let mut result = ProbeResult::default();
    match condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            match super::waits_ssrf::fetch(url, policy).await {
                FetchOutcome::Ok { body, .. } => {
                    let found = body.contains(text);
                    result.saw_text = Some(found);
                    result.satisfied =
                        matches!(condition, WaitCondition::UrlContains { .. }) && found;
                }
                FetchOutcome::Blocked { reason } => result.blocked = Some(reason),
                FetchOutcome::Http { status, .. } => result.error = Some(format!("HTTP {status}")),
                FetchOutcome::Network { error } => result.error = Some(error),
            }
        }
        WaitCondition::FileExists { path }
        | WaitCondition::FileMissing { path }
        | WaitCondition::FileChanged { path } => {
            if let Err(e) = validate_file_path(Path::new(path), &host.options().data_dir) {
                result.error = Some(e.into());
                return result;
            }
            if !matches!(condition, WaitCondition::FileChanged { .. }) {
                match fs::metadata(path) {
                    Ok(_) => {
                        result.satisfied = matches!(condition, WaitCondition::FileExists { .. })
                    }
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                        result.satisfied = matches!(condition, WaitCondition::FileMissing { .. })
                    }
                    Err(e) => result.error = Some(e.to_string()),
                }
                return result;
            }
            match fingerprint(Path::new(path)) {
                Ok(fp) => {
                    result.satisfied = match condition {
                        WaitCondition::FileExists { .. } => fp.exists,
                        WaitCondition::FileMissing { .. } => !fp.exists,
                        _ => false,
                    };
                    result.fingerprint = Some(fp);
                }
                Err(e) => result.error = Some(e.to_string()),
            }
        }
        WaitCondition::ProcessGone { pid } => match process_start(*pid) {
            Ok(start) => {
                result.start_id = start;
                result.satisfied = start.is_none();
            }
            Err(e) => result.error = Some(e.to_string()),
        },
        WaitCondition::ThreadIdle { thread_id } => {
            if thread_id == caller {
                result.error = Some("cannot wait on caller thread".into());
            } else if let Some(card) = host.store().card(thread_id) {
                result.satisfied = card.active_run_id.is_none();
            } else {
                result.error = Some("thread not found".into());
            }
        }
    }
    result
}

fn error(code: ErrorCode, reason: &str, message: impl Into<String>) -> SurfaceResult {
    SurfaceResult::err(code, reason, message, false)
}

fn condition_kind(c: &WaitCondition) -> &'static str {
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

fn watching(entry: &WaitEntry) -> SurfaceResult {
    let mut value = serde_json::json!({ "state": "watching", "waitId": entry.wait_id, "kind": condition_kind(&entry.condition), "expiresAt": entry.expires_at });
    if matches!(entry.condition, WaitCondition::UrlMissing { .. }) {
        value["sawText"] = entry.saw_text.into();
    }
    SurfaceResult::ok(value)
}

#[allow(clippy::result_large_err)] // Keep the same envelope as registration.
fn quota(state: &WaitsState, caller: &WaitCaller) -> Result<(), SurfaceResult> {
    let (exceeded, label) = if state.entries.len() >= 50 {
        (true, "host")
    } else if state
        .entries
        .iter()
        .filter(|w| w.bot_id == caller.bot.bot_id)
        .count()
        >= 10
    {
        (true, "bot")
    } else if caller.worker.as_ref().is_some_and(|worker| {
        state
            .entries
            .iter()
            .any(|w| w.worker.as_ref() == Some(worker))
    }) {
        (true, "worker")
    } else {
        (false, "")
    };
    if exceeded {
        Err(error(
            ErrorCode::ResourceExhausted,
            "quota_exceeded",
            format!("{label} wait limit exceeded"),
        ))
    } else {
        Ok(())
    }
}

#[allow(dead_code)]
pub(crate) async fn wait_until(
    host: &Host,
    caller: &Caller,
    args: crate::api::BotWaitUntilArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let key = args
        .client_request_id
        .as_deref()
        .map(|key| crate::util::stable_id(&[caller.thread_id.as_str(), "bot.wait_until", key]));
    let policy = {
        let state = host.inner.bot.waits.lock().expect("waits lock");
        if !state.loaded {
            return error(
                ErrorCode::Unavailable,
                "waits_unavailable",
                "wait state could not be loaded",
            );
        }
        if let Some(entry) = state
            .entries
            .iter()
            .find(|entry| key.is_some() && entry.idem_key == key)
        {
            return watching(entry);
        }
        #[cfg(test)]
        if state.allow_loopback {
            super::waits_ssrf::SsrfPolicy::AllowLoopbackForTests
        } else {
            super::waits_ssrf::SsrfPolicy::Strict
        }
        #[cfg(not(test))]
        {
            super::waits_ssrf::SsrfPolicy::Strict
        }
    };
    let ttl = match validate_ttl(args.ttl_seconds) {
        Ok(ttl) => ttl,
        Err(e) => return error(ErrorCode::InvalidRequest, "invalid_argument", e),
    };
    match &args.condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            if let Err(e) = validate_text(text) {
                return error(ErrorCode::InvalidRequest, "invalid_argument", e);
            }
            if let Err(e) = super::waits_ssrf::parse_target(url, policy) {
                return error(ErrorCode::PermissionDenied, "ssrf_blocked", e.to_string());
            }
        }
        WaitCondition::FileExists { path }
        | WaitCondition::FileMissing { path }
        | WaitCondition::FileChanged { path } => {
            if !Path::new(path).is_absolute() {
                return error(
                    ErrorCode::InvalidRequest,
                    "invalid_argument",
                    "path must be absolute",
                );
            }
            if let Err(e) = validate_file_path(Path::new(path), &host.options().data_dir) {
                return error(ErrorCode::PermissionDenied, "not_allowed", e);
            }
        }
        _ => {}
    }
    {
        let state = host.inner.bot.waits.lock().expect("waits lock");
        if let Err(e) = quota(&state, &who) {
            return e;
        }
    }
    let probed = probe(host, policy, &args.condition, &caller.thread_id).await;
    if let Some(blocked) = probed.blocked {
        return error(ErrorCode::PermissionDenied, "ssrf_blocked", blocked);
    }
    if probed.satisfied && !matches!(args.condition, WaitCondition::UrlMissing { .. }) {
        return SurfaceResult::ok(serde_json::json!({"state":"already", "matched":true}));
    }
    if let Some(ref e) = probed.error
        && !matches!(
            args.condition,
            WaitCondition::UrlContains { .. } | WaitCondition::UrlMissing { .. }
        )
    {
        return error(ErrorCode::InvalidRequest, "invalid_argument", e);
    }
    #[cfg(test)]
    {
        let hook = host
            .inner
            .bot
            .waits
            .lock()
            .expect("waits lock")
            .race_hook
            .take();
        if let Some(hook) = hook {
            hook(host);
        }
    }
    let now = chrono::Utc::now();
    let expires = now + chrono::Duration::seconds(ttl as i64);
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    if host
        .bot(&who.bot.bot_id)
        .is_none_or(|bot| bot.archived_at.is_some())
        || super::output_still_valid(host, &who.thread).is_err()
        || host
            .store()
            .card(&who.thread)
            .is_none_or(|card| card.active_run_id.as_ref() != Some(&caller.run_id))
    {
        return error(
            ErrorCode::FailedPrecondition,
            "state_changed",
            "caller state changed",
        );
    }
    if let Some(entry) = state
        .entries
        .iter()
        .find(|entry| key.is_some() && entry.idem_key == key)
    {
        return watching(entry);
    }
    if let Err(e) = quota(&state, &who) {
        return e;
    }
    let poll_seconds = if matches!(
        args.condition,
        WaitCondition::UrlContains { .. } | WaitCondition::UrlMissing { .. }
    ) {
        60
    } else {
        5
    };
    let entry = WaitEntry {
        wait_id: crate::util::new_id("wait"),
        bot_id: who.bot.bot_id,
        thread: who.thread,
        worker: who.worker,
        idem_key: key,
        condition: args.condition,
        label: args.label,
        created_at: now.to_rfc3339(),
        expires_at: expires.to_rfc3339(),
        saw_text: probed.saw_text.unwrap_or(false),
        baseline: probed.fingerprint,
        process_start_id: probed.start_id,
        backoff_ms: if poll_seconds == 60 {
            URL_POLL_BASE_MS
        } else {
            0
        },
        next_poll_at: (now + chrono::Duration::seconds(poll_seconds)).to_rfc3339(),
        last_error: probed.error,
    };
    state.entries.push(entry.clone());
    if let Err(e) = save(&host.options().data_dir.join("bot-waits.json"), &state) {
        state.entries.pop();
        return error(ErrorCode::Unavailable, "waits_unwritable", e.to_string());
    }
    watching(&entry)
}

fn visible(entry: &WaitEntry, caller: &WaitCaller) -> bool {
    entry.bot_id == caller.bot.bot_id
        && caller
            .worker
            .as_ref()
            .is_none_or(|worker| entry.worker.as_ref() == Some(worker))
}

fn target(c: &WaitCondition) -> String {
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

#[allow(dead_code)]
pub(crate) fn list_waits(
    host: &Host,
    caller: &Caller,
    _args: crate::api::BotListWaitsArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let state = host.inner.bot.waits.lock().expect("waits lock");
    if !state.loaded {
        return error(
            ErrorCode::Unavailable,
            "waits_unavailable",
            "wait state could not be loaded",
        );
    }
    let waits: Vec<_> = state.entries.iter().filter(|entry| visible(entry, &who)).map(|entry| {
        let mut value = serde_json::json!({ "waitId":entry.wait_id, "kind":condition_kind(&entry.condition), "target":target(&entry.condition), "label":entry.label, "state":"watching", "createdAt":entry.created_at, "expiresAt":entry.expires_at, "nextPollAt":entry.next_poll_at, "lastError":entry.last_error });
        if matches!(entry.condition, WaitCondition::UrlMissing { .. }) { value["sawText"] = entry.saw_text.into(); }
        value
    }).collect();
    let pending = state
        .pending
        .iter()
        .filter(|wake| {
            wake.bot_id == who.bot.bot_id
                && who
                    .worker
                    .as_ref()
                    .is_none_or(|worker| &wake.thread == worker)
        })
        .count();
    SurfaceResult::ok(serde_json::json!({ "waits":waits, "pendingWakes":pending }))
}

#[allow(dead_code)]
pub(crate) fn cancel_wait(
    host: &Host,
    caller: &Caller,
    args: crate::api::BotCancelWaitArgs,
) -> SurfaceResult {
    let who = match resolve_caller(host, caller) {
        Ok(who) => who,
        Err(e) => return e,
    };
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    if !state.loaded {
        return error(
            ErrorCode::Unavailable,
            "waits_unavailable",
            "wait state could not be loaded",
        );
    }
    let Some(index) = state
        .entries
        .iter()
        .position(|entry| entry.wait_id == args.wait_id && visible(entry, &who))
    else {
        return error(ErrorCode::NotFound, "not_found", "wait not found");
    };
    let entry = state.entries.remove(index);
    if let Err(e) = save(&host.options().data_dir.join("bot-waits.json"), &state) {
        state.entries.insert(index, entry);
        return error(ErrorCode::Unavailable, "waits_unwritable", e.to_string());
    }
    SurfaceResult::ok(serde_json::json!({ "cancelled":true, "waitId":args.wait_id }))
}

#[cfg(test)]
mod integration_tests {
    use super::*;
    use crate::api::{BotCancelWaitArgs, BotListWaitsArgs, BotWaitUntilArgs};
    use goat2_contracts::{ClientFrame, InputMode, ThreadKind};
    use std::sync::Arc;

    async fn fixture(dir: &Path) -> (Host, Caller) {
        let (store, _) = crate::store::LaneAStore::open(dir).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript {
                auto_finish: false,
                ..Default::default()
            },
        ));
        let host = Host::open(
            crate::core::HostOptions::new(dir.to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake,
            crate::stall::StallRecorder::open(dir).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        let bot = host.bots_snapshot()[0].clone();
        crate::api::WsHost::command(
            &host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "r".into(),
                client_request_id: "input".into(),
                thread_id: bot.session_thread_id.clone(),
                text: "test".into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                model_override: None,
            },
        )
        .await
        .unwrap();
        let card = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let card = host.store().card(&bot.session_thread_id).unwrap();
                if card.active_run_id.is_some() {
                    break card;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("run started");
        let caller = Caller {
            thread_id: card.id,
            run_id: card.active_run_id.unwrap(),
            process_generation: 0,
            kind: ThreadKind::Bot,
        };
        (host, caller)
    }
    fn args(path: &Path, key: Option<&str>) -> BotWaitUntilArgs {
        BotWaitUntilArgs {
            condition: WaitCondition::FileExists {
                path: path.to_string_lossy().into_owned(),
            },
            ttl_seconds: None,
            label: None,
            client_request_id: key.map(str::to_owned),
        }
    }
    fn value(result: SurfaceResult) -> serde_json::Value {
        match result {
            SurfaceResult::Ok { value, .. } => value,
            other => panic!("unexpected {other:?}"),
        }
    }
    fn reason(result: SurfaceResult) -> String {
        match result {
            SurfaceResult::Error { error } => error.reason,
            other => panic!("unexpected {other:?}"),
        }
    }

    #[tokio::test]
    async fn already_idempotency_cancel_and_quota() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let existing = dir.path().join("existing");
        fs::write(&existing, b"x").unwrap();
        let result = value(wait_until(&host, &caller, args(&existing, None)).await);
        assert_eq!(result["state"], "already");
        assert!(host.inner.bot.waits.lock().unwrap().entries.is_empty());
        assert!(!dir.path().join("bot-waits.json").exists());
        let missing = dir.path().join("missing");
        for ttl in [59, 168 * 3600 + 1] {
            let mut invalid = args(&missing, None);
            invalid.ttl_seconds = Some(ttl);
            assert_eq!(
                reason(wait_until(&host, &caller, invalid).await),
                "invalid_argument"
            );
        }
        if let Some(home) = std::env::var_os("HOME") {
            let protected = Path::new(&home).join(".ssh/id_rsa");
            assert_eq!(
                reason(wait_until(&host, &caller, args(&protected, None)).await),
                "not_allowed"
            );
        }
        let first = value(wait_until(&host, &caller, args(&missing, Some("one"))).await);
        let second = value(wait_until(&host, &caller, args(&missing, Some("one"))).await);
        assert_eq!(first["waitId"], second["waitId"]);
        for i in 0..9 {
            assert_eq!(
                value(
                    wait_until(&host, &caller, args(&missing, Some(&format!("other-{i}")))).await
                )["state"],
                "watching"
            );
        }
        assert_eq!(
            reason(wait_until(&host, &caller, args(&missing, Some("overflow"))).await),
            "quota_exceeded"
        );
        let wait_id = first["waitId"].as_str().unwrap().to_owned();
        let cancelled = value(cancel_wait(
            &host,
            &caller,
            BotCancelWaitArgs {
                wait_id: wait_id.clone(),
                client_request_id: None,
            },
        ));
        assert_eq!(cancelled["cancelled"], true);
        assert_eq!(
            reason(cancel_wait(
                &host,
                &caller,
                BotCancelWaitArgs {
                    wait_id: wait_id.clone(),
                    client_request_id: None
                }
            )),
            "not_found"
        );
        let stored = fs::read_to_string(dir.path().join("bot-waits.json")).unwrap();
        assert!(!stored.contains(&wait_id));
        assert_eq!(
            value(list_waits(&host, &caller, BotListWaitsArgs {}))["waits"]
                .as_array()
                .unwrap()
                .len(),
            9
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn archive_race_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        host.inner.bot.waits.lock().unwrap().race_hook = Some(|host| {
            host.inner.bots.lock().unwrap()[0].archived_at = Some("2026-01-01T00:00:00Z".into());
        });
        assert_eq!(
            reason(wait_until(&host, &caller, args(&dir.path().join("missing"), None)).await),
            "state_changed"
        );
        assert!(host.inner.bot.waits.lock().unwrap().entries.is_empty());
        host.shutdown().await;
    }

    #[tokio::test]
    async fn quota_race_is_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let missing = dir.path().join("missing");
        value(wait_until(&host, &caller, args(&missing, Some("seed"))).await);
        host.inner.bot.waits.lock().unwrap().race_hook = Some(|host| {
            let mut state = host.inner.bot.waits.lock().unwrap();
            let seed = state.entries[0].clone();
            for i in 0..9 {
                let mut entry = seed.clone();
                entry.wait_id = format!("raced-{i}");
                entry.idem_key = None;
                state.entries.push(entry);
            }
        });
        assert_eq!(
            reason(wait_until(&host, &caller, args(&missing, Some("raced"))).await),
            "quota_exceeded"
        );
        assert_eq!(host.inner.bot.waits.lock().unwrap().entries.len(), 10);
        let stored = fs::read_to_string(dir.path().join("bot-waits.json")).unwrap();
        assert!(!stored.contains("raced-"));
        host.shutdown().await;
    }

    #[tokio::test]
    async fn host_quota_counts_waits_across_bots() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let missing = dir.path().join("missing");
        value(wait_until(&host, &caller, args(&missing, None)).await);
        {
            let mut state = host.inner.bot.waits.lock().unwrap();
            let seed = state.entries[0].clone();
            for i in 0..49 {
                let mut entry = seed.clone();
                entry.wait_id = format!("host-{i}");
                entry.bot_id = BotId::new(format!("bot-{}", i / 9));
                state.entries.push(entry);
            }
        }
        assert_eq!(
            reason(wait_until(&host, &caller, args(&missing, None)).await),
            "quota_exceeded"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn worker_is_limited_to_one_wait() {
        use goat2_contracts::{ChildStarted, ItemId, LogEvent, ParentRef};
        let dir = tempfile::tempdir().unwrap();
        let (host, bot_caller) = fixture(dir.path()).await;
        let missing = dir.path().join("missing");
        let bot_wait = value(wait_until(&host, &bot_caller, args(&missing, None)).await);
        let bot_wait_id = bot_wait["waitId"].as_str().unwrap().to_owned();
        let bot_card = host.store().card(&bot_caller.thread_id).unwrap();
        let item = ItemId::new("worker-item");
        let worker = crate::core::commands::create_thread(
            &host,
            None,
            crate::core::commands::NewThread {
                project_id: None,
                kind: ThreadKind::Worker,
                title: "worker".into(),
                bot_id: None,
                parent: Some(ParentRef {
                    thread_id: bot_caller.thread_id.clone(),
                    by_item_id: item.clone(),
                }),
                launched_by: None,
                bot_work_kind: None,
                side_chat_of: None,
                engine: bot_card.engine,
            },
        )
        .unwrap();
        host.append(
            &bot_caller.thread_id,
            vec![LogEvent::ChildStarted(ChildStarted {
                child_thread_id: worker.id.clone(),
                task: "worker".into(),
                by_item_id: item,
            })],
        )
        .unwrap();
        crate::api::WsHost::command(
            &host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "worker-r".into(),
                client_request_id: "worker-input".into(),
                thread_id: worker.id.clone(),
                text: "test".into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                model_override: None,
            },
        )
        .await
        .unwrap();
        let card = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let card = host.store().card(&worker.id).unwrap();
                if card.active_run_id.is_some() {
                    break card;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("worker started");
        let caller = Caller {
            thread_id: card.id,
            run_id: card.active_run_id.unwrap(),
            process_generation: 0,
            kind: ThreadKind::Worker,
        };
        assert_eq!(
            value(wait_until(&host, &caller, args(&missing, None)).await)["state"],
            "watching"
        );
        assert_eq!(
            reason(wait_until(&host, &caller, args(&missing, None)).await),
            "quota_exceeded"
        );
        assert_eq!(
            value(list_waits(&host, &caller, BotListWaitsArgs {}))["waits"]
                .as_array()
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            reason(cancel_wait(
                &host,
                &caller,
                BotCancelWaitArgs {
                    wait_id: bot_wait_id,
                    client_request_id: None
                }
            )),
            "not_found"
        );
        host.shutdown().await;
    }

    #[tokio::test]
    async fn matched_wait_is_durable_while_fenced() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let missing = dir.path().join("later");
        let wait = value(wait_until(&host, &caller, args(&missing, None)).await);
        let id = wait["waitId"].as_str().unwrap().to_owned();
        host.inner.bot.waits.lock().unwrap().fence_refused = true;
        fs::write(&missing, b"ready").unwrap();
        let now = chrono::Utc::now() + chrono::Duration::seconds(10);
        tick_once(&host, now).await;
        let persisted_wake = {
            let state = host.inner.bot.waits.lock().unwrap();
            assert!(state.entries.is_empty());
            assert_eq!(state.pending.len(), 1);
            assert_eq!(state.pending[0].reason, "matched");
            assert_eq!(state.pending[0].attempts, 1);
            state.pending[0].clone()
        };
        assert!(
            fs::read_to_string(dir.path().join("bot-waits.json"))
                .unwrap()
                .contains(&id)
        );
        host.inner.bot.waits.lock().unwrap().fence_refused = false;
        tick_once(&host, now + chrono::Duration::minutes(2)).await;
        // Simulate a crash after input acceptance but before removing the durable outbox row.
        {
            let mut state = host.inner.bot.waits.lock().unwrap();
            assert!(state.pending.is_empty());
            state.pending.push(persisted_wake);
            save(&dir.path().join("bot-waits.json"), &state).unwrap();
        }
        tick_once(&host, now + chrono::Duration::minutes(3)).await;
        assert!(host.inner.bot.waits.lock().unwrap().pending.is_empty());
        let key = format!("bot-wait:{id}:matched");
        let count = host.store().read_after(&caller.thread_id, 0).unwrap().into_iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key)).count();
        assert_eq!(count, 1);
        host.shutdown().await;
    }

    #[tokio::test]
    async fn human_input_with_same_key_does_not_hide_system_wake() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let path = dir.path().join("later");
        let wait = value(wait_until(&host, &caller, args(&path, None)).await);
        let key = format!("bot-wait:{}:matched", wait["waitId"].as_str().unwrap());
        crate::api::WsHost::command(
            &host,
            ClientFrame::SendInput {
                machine: None,
                context_records: None,
                req_id: "collision".into(),
                client_request_id: key.clone(),
                thread_id: caller.thread_id.clone(),
                text: "human input".into(),
                mode: InputMode::Followup,
                attachments: None,
                workspace_strategy: None,
                model_override: None,
            },
        )
        .await
        .unwrap();
        fs::write(&path, b"ready").unwrap();
        tick_once(&host, chrono::Utc::now() + chrono::Duration::seconds(10)).await;
        let system_count = host.store().read_after(&caller.thread_id, 0).unwrap().into_iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key && matches!(a.from, goat2_contracts::InputSource::System))).count();
        assert_eq!(system_count, 1);
        host.shutdown().await;
    }

    async fn mock_server() -> (
        String,
        Arc<std::sync::Mutex<String>>,
        tokio::task::JoinHandle<()>,
    ) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let reply = Arc::new(std::sync::Mutex::new(response("200 OK", "", "absent")));
        let shared = reply.clone();
        let task = tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let shared = shared.clone();
                tokio::spawn(async move {
                    let mut buf = [0u8; 4096];
                    if stream.read(&mut buf).await.is_ok() {
                        let response = shared.lock().unwrap().clone();
                        let _ = stream.write_all(response.as_bytes()).await;
                    }
                });
            }
        });
        (format!("http://{addr}/"), reply, task)
    }

    fn response(status: &str, headers: &str, body: &str) -> String {
        format!(
            "HTTP/1.1 {status}\r\n{headers}Content-Length: {}\r\nConnection: close\r\n\r\n{body}",
            body.len()
        )
    }

    fn url_args(url: String, missing: bool) -> BotWaitUntilArgs {
        let condition = if missing {
            WaitCondition::UrlMissing {
                url,
                text: "needle".into(),
            }
        } else {
            WaitCondition::UrlContains {
                url,
                text: "needle".into(),
            }
        };
        BotWaitUntilArgs {
            condition,
            ttl_seconds: None,
            label: None,
            client_request_id: None,
        }
    }

    #[tokio::test]
    async fn missing_url_waits_until_text_has_been_seen() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let (url, reply, server) = mock_server().await;
        {
            let mut state = host.inner.bot.waits.lock().unwrap();
            state.allow_loopback = true;
            state.fence_refused = true;
        }
        let wait = value(wait_until(&host, &caller, url_args(url, true)).await);
        assert_eq!(wait["sawText"], false);
        let now = chrono::Utc::now();
        tick_once(&host, now + chrono::Duration::seconds(65)).await;
        assert!(!host.inner.bot.waits.lock().unwrap().entries[0].saw_text);
        *reply.lock().unwrap() = response("200 OK", "", "needle");
        tick_once(&host, now + chrono::Duration::seconds(130)).await;
        assert!(host.inner.bot.waits.lock().unwrap().entries[0].saw_text);
        *reply.lock().unwrap() = response("200 OK", "", "absent");
        tick_once(&host, now + chrono::Duration::seconds(195)).await;
        {
            let state = host.inner.bot.waits.lock().unwrap();
            assert!(state.entries.is_empty());
            assert_eq!(state.pending[0].reason, "matched");
        }
        server.abort();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn blocked_addresses_and_redirects_are_rejected() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        for url in ["http://169.254.169.254/", "http://[::ffff:127.0.0.1]/"] {
            assert_eq!(
                reason(wait_until(&host, &caller, url_args(url.into(), false)).await),
                "ssrf_blocked"
            );
        }
        let (url, reply, server) = mock_server().await;
        {
            let mut state = host.inner.bot.waits.lock().unwrap();
            state.allow_loopback = true;
            state.fence_refused = true;
        }
        value(wait_until(&host, &caller, url_args(url, false)).await);
        *reply.lock().unwrap() = response("302 Found", "Location: http://169.254.169.254/\r\n", "");
        tick_once(&host, chrono::Utc::now() + chrono::Duration::seconds(65)).await;
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().pending[0].reason,
            "ssrf_blocked"
        );
        server.abort();
        host.shutdown().await;
    }

    #[tokio::test]
    async fn url_errors_back_off_and_success_resets() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let (url, reply, server) = mock_server().await;
        host.inner.bot.waits.lock().unwrap().allow_loopback = true;
        *reply.lock().unwrap() = response("503 Unavailable", "", "");
        value(wait_until(&host, &caller, url_args(url, false)).await);
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().entries[0].backoff_ms,
            60_000
        );
        {
            let state = host.inner.bot.waits.lock().unwrap();
            let entry = &state.entries[0];
            let created = chrono::DateTime::parse_from_rfc3339(&entry.created_at).unwrap();
            let next = chrono::DateTime::parse_from_rfc3339(&entry.next_poll_at).unwrap();
            assert_eq!((next - created).num_seconds(), 60);
        }
        let now = chrono::Utc::now();
        tick_once(&host, now + chrono::Duration::seconds(65)).await;
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().entries[0].backoff_ms,
            120_000
        );
        assert_next_poll(&host, now + chrono::Duration::seconds(65), 120);
        *reply.lock().unwrap() = response("429 Too Many Requests", "Retry-After: 600\r\n", "");
        tick_once(&host, now + chrono::Duration::seconds(190)).await;
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().entries[0].backoff_ms,
            600_000
        );
        assert_next_poll(&host, now + chrono::Duration::seconds(190), 600);
        tick_once(&host, now + chrono::Duration::seconds(795)).await;
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().entries[0].backoff_ms,
            900_000
        );
        assert_next_poll(&host, now + chrono::Duration::seconds(795), 900);
        *reply.lock().unwrap() = response("200 OK", "", "absent");
        tick_once(&host, now + chrono::Duration::seconds(1700)).await;
        assert_eq!(
            host.inner.bot.waits.lock().unwrap().entries[0].backoff_ms,
            60_000
        );
        assert_next_poll(&host, now + chrono::Duration::seconds(1700), 60);
        *reply.lock().unwrap() = response("503 Unavailable", "", "");
        tick_once(&host, now + chrono::Duration::seconds(1765)).await;
        assert_next_poll(&host, now + chrono::Duration::seconds(1765), 120);
        server.abort();
        host.shutdown().await;
    }

    fn assert_next_poll(host: &Host, now: Now, seconds: i64) {
        let state = host.inner.bot.waits.lock().unwrap();
        let next = chrono::DateTime::parse_from_rfc3339(&state.entries[0].next_poll_at).unwrap();
        assert_eq!(
            (next.with_timezone(&chrono::Utc) - now).num_seconds(),
            seconds
        );
    }

    #[tokio::test]
    async fn pending_wake_survives_restart_and_is_delivered_once() {
        let dir = tempfile::tempdir().unwrap();
        let (host, caller) = fixture(dir.path()).await;
        let path = dir.path().join("later");
        let wait = value(wait_until(&host, &caller, args(&path, None)).await);
        let id = wait["waitId"].as_str().unwrap().to_owned();
        host.inner.bot.waits.lock().unwrap().fence_refused = true;
        fs::write(&path, b"ready").unwrap();
        let now = chrono::Utc::now() + chrono::Duration::seconds(10);
        tick_once(&host, now).await;
        {
            let mut state = host.inner.bot.waits.lock().unwrap();
            state.pending[0].next_attempt_at = chrono::Utc::now().to_rfc3339();
        }
        host.shutdown().await;
        drop(host);
        let (store, _) = crate::store::LaneAStore::open(dir.path()).unwrap();
        let fake = Arc::new(crate::engine::fake::FakeEngine::new(
            crate::engine::fake::FakeScript {
                auto_finish: false,
                ..Default::default()
            },
        ));
        let host = Host::open(
            crate::core::HostOptions::new(dir.path().to_path_buf(), 1, "t".into(), "/tmp".into()),
            Arc::new(store),
            fake,
            crate::stall::StallRecorder::open(dir.path()).unwrap(),
        )
        .unwrap();
        host.set_mcp_url("http://127.0.0.1:1/mcp".into());
        host.start(&[]).await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                if host.inner.bot.waits.lock().unwrap().pending.is_empty() {
                    break;
                }
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("startup ticker delivered pending wake");
        tick_once(&host, chrono::Utc::now() + chrono::Duration::seconds(2)).await;
        let key = format!("bot-wait:{id}:matched");
        let count = host.store().read_after(&caller.thread_id, 0).unwrap().into_iter().filter(|line| matches!(&line.event, goat2_contracts::LogEvent::InputAccepted(a) if a.client_request_id == key)).count();
        assert_eq!(count, 1);
        host.shutdown().await;
    }
}

const LOCAL_POLL_MS: u64 = 5_000;
const URL_POLL_BASE_MS: u64 = 60_000;
const URL_BACKOFF_MAX_MS: u64 = 900_000;
const MAX_CONCURRENT_URL_PROBES: usize = 4;
const WAKE_RETRY_MIN_MS: u64 = 30_000;
const WAKE_RETRY_MAX_MS: u64 = 1_800_000;

type Now = chrono::DateTime<chrono::Utc>;

fn due(when: &str, now: Now) -> bool {
    chrono::DateTime::parse_from_rfc3339(when).is_ok_and(|date| date <= now)
}

fn persist_mutation(host: &Host, state: &mut WaitsState, before: WaitsState) -> bool {
    match save(&host.options().data_dir.join("bot-waits.json"), state) {
        Ok(()) => true,
        Err(err) => {
            *state = before;
            tracing::warn!(%err, "bot waits could not be saved");
            false
        }
    }
}

fn fire(host: &Host, id: &str, reason: &str, now: Now) {
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    let Some(index) = state.entries.iter().position(|entry| entry.wait_id == id) else {
        return;
    };
    let before = state.clone();
    let entry = state.entries.remove(index);
    state.pending.push(PendingWake {
        wait_id: entry.wait_id,
        bot_id: entry.bot_id,
        thread: entry.thread,
        reason: reason.into(),
        kind: condition_kind(&entry.condition).into(),
        label: entry.label,
        attempts: 0,
        next_attempt_at: now.to_rfc3339(),
    });
    persist_mutation(host, &mut state, before);
}

async fn poll_entry(
    host: &Host,
    entry: WaitEntry,
    now: Now,
    semaphore: std::sync::Arc<tokio::sync::Semaphore>,
    policy: super::waits_ssrf::SsrfPolicy,
) {
    use super::waits_ssrf::FetchOutcome;
    if due(&entry.expires_at, now) {
        fire(host, &entry.wait_id, "expired", now);
        return;
    }
    if !due(&entry.next_poll_at, now) {
        return;
    }
    match &entry.condition {
        WaitCondition::UrlContains { url, text } | WaitCondition::UrlMissing { url, text } => {
            let Ok(_permit) = semaphore.acquire().await else {
                return;
            };
            let result = super::waits_ssrf::fetch(url, policy).await;
            match result {
                FetchOutcome::Blocked { .. } => fire(host, &entry.wait_id, "ssrf_blocked", now),
                FetchOutcome::Ok {
                    body, truncated, ..
                } => {
                    let found = body.contains(text);
                    let matched = match &entry.condition {
                        WaitCondition::UrlContains { .. } => found,
                        WaitCondition::UrlMissing { .. } => !found && !truncated && entry.saw_text,
                        _ => false,
                    };
                    if matched {
                        fire(host, &entry.wait_id, "matched", now);
                        return;
                    }
                    let mut state = host.inner.bot.waits.lock().expect("waits lock");
                    let Some(index) = state
                        .entries
                        .iter()
                        .position(|e| e.wait_id == entry.wait_id)
                    else {
                        return;
                    };
                    let before = state.clone();
                    let current = &mut state.entries[index];
                    if matches!(entry.condition, WaitCondition::UrlMissing { .. }) && found {
                        current.saw_text = true;
                    }
                    current.backoff_ms = URL_POLL_BASE_MS;
                    current.last_error = None;
                    current.next_poll_at = (now
                        + chrono::Duration::milliseconds(URL_POLL_BASE_MS as i64))
                    .to_rfc3339();
                    persist_mutation(host, &mut state, before);
                }
                FetchOutcome::Http {
                    status,
                    retry_after,
                } => update_url_error(
                    host,
                    &entry.wait_id,
                    now,
                    format!("HTTP {status}"),
                    retry_after,
                ),
                FetchOutcome::Network { error } => {
                    update_url_error(host, &entry.wait_id, now, error, None)
                }
            }
        }
        _ => {
            let result = probe(host, policy, &entry.condition, &entry.thread).await;
            let matched = match &entry.condition {
                WaitCondition::FileChanged { .. } => result
                    .fingerprint
                    .as_ref()
                    .zip(entry.baseline.as_ref())
                    .is_some_and(|(current, baseline)| current != baseline),
                WaitCondition::ProcessGone { .. } => {
                    result.error.is_none()
                        && process_is_gone(entry.process_start_id, result.start_id)
                }
                _ => result.satisfied,
            };
            if matched {
                fire(host, &entry.wait_id, "matched", now);
                return;
            }
            let mut state = host.inner.bot.waits.lock().expect("waits lock");
            let Some(index) = state
                .entries
                .iter()
                .position(|e| e.wait_id == entry.wait_id)
            else {
                return;
            };
            let before = state.clone();
            state.entries[index].last_error = result.error;
            state.entries[index].next_poll_at =
                (now + chrono::Duration::milliseconds(LOCAL_POLL_MS as i64)).to_rfc3339();
            persist_mutation(host, &mut state, before);
        }
    }
}

fn update_url_error(
    host: &Host,
    id: &str,
    now: Now,
    reason: String,
    retry_after: Option<std::time::Duration>,
) {
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    let Some(index) = state.entries.iter().position(|entry| entry.wait_id == id) else {
        return;
    };
    let before = state.clone();
    let entry = &mut state.entries[index];
    let retry = retry_after
        .map(|d| d.as_millis().min(u128::from(URL_BACKOFF_MAX_MS)) as u64)
        .unwrap_or(0)
        .clamp(0, URL_BACKOFF_MAX_MS);
    let next = if entry.backoff_ms == 0 {
        URL_POLL_BASE_MS
    } else {
        entry.backoff_ms.saturating_mul(2).min(URL_BACKOFF_MAX_MS)
    }
    .max(if retry > 0 {
        retry.max(URL_POLL_BASE_MS)
    } else {
        0
    });
    entry.backoff_ms = next;
    entry.last_error = Some(reason.chars().take(160).collect());
    entry.next_poll_at = (now + chrono::Duration::milliseconds(next as i64)).to_rfc3339();
    persist_mutation(host, &mut state, before);
}

async fn deliver(host: &Host, wake: PendingWake, now: Now) {
    use crate::core::actor::{Msg, NewInput};
    use goat2_contracts::{InputMode, InputSource};
    if host.store().card(&wake.thread).is_none()
        || host
            .bot(&wake.bot_id)
            .is_none_or(|bot| bot.archived_at.is_some())
    {
        let mut state = host.inner.bot.waits.lock().expect("waits lock");
        if let Some(index) = state.pending.iter().position(|w| w.wait_id == wake.wait_id) {
            let before = state.clone();
            state.pending.remove(index);
            if persist_mutation(host, &mut state, before) {
                tracing::info!(wait_id = %wake.wait_id, "dropped wait wake for missing thread or archived bot");
            }
        }
        return;
    }
    #[cfg(test)]
    let refused = host
        .inner
        .bot
        .waits
        .lock()
        .expect("waits lock")
        .fence_refused;
    #[cfg(not(test))]
    let refused = false;
    let allowed = if refused {
        false
    } else {
        super::output_allowed(host, &wake.thread).await.is_ok()
    };
    let success = if allowed {
        let label = wake
            .label
            .as_deref()
            .filter(|label| !label.contains('?') && !label.contains('@'))
            .map(|label| {
                let clean: String = label
                    .chars()
                    .filter(|ch| !ch.is_control())
                    .take(80)
                    .collect();
                format!(", {clean}")
            })
            .unwrap_or_default();
        let input = NewInput {
            caller_run: None,
            from: InputSource::System,
            created_by: None,
            sender_thread_id: None,
            creation_source: None,
            text: format!(
                "Wait {} ({}{}) ended: {}.",
                wake.wait_id, wake.kind, label, wake.reason
            ),
            attachments: Vec::new(),
            context_records: Vec::new(),
            mode: Some(InputMode::Followup),
            client_request_id: format!("bot-wait:{}:{}", wake.wait_id, wake.reason),
            kind: None,
            source: None,
            request_hash: None,
            target_boundary: None,
            model_override: None,
        };
        crate::core::commands::ask(host, &wake.thread, |tx| Msg::Input(input, tx))
            .await
            .is_ok()
    } else {
        false
    };
    let mut state = host.inner.bot.waits.lock().expect("waits lock");
    let Some(index) = state.pending.iter().position(|w| w.wait_id == wake.wait_id) else {
        return;
    };
    let before = state.clone();
    if success {
        state.pending.remove(index);
    } else {
        let current = &mut state.pending[index];
        current.attempts = current.attempts.saturating_add(1);
        let delay = WAKE_RETRY_MIN_MS
            .saturating_mul(
                1u64.checked_shl(current.attempts.min(63))
                    .unwrap_or(u64::MAX),
            )
            .min(WAKE_RETRY_MAX_MS);
        current.next_attempt_at = (now + chrono::Duration::milliseconds(delay as i64)).to_rfc3339();
    }
    persist_mutation(host, &mut state, before);
}

pub(crate) async fn tick_once(host: &Host, now: Now) {
    use futures_util::future::join_all;
    let _tick = host.inner.bot.waits_tick.lock().await;
    let (entries, policy) = {
        let state = host.inner.bot.waits.lock().expect("waits lock");
        if !state.loaded {
            return;
        }
        #[cfg(test)]
        let policy = if state.allow_loopback {
            super::waits_ssrf::SsrfPolicy::AllowLoopbackForTests
        } else {
            super::waits_ssrf::SsrfPolicy::Strict
        };
        #[cfg(not(test))]
        let policy = super::waits_ssrf::SsrfPolicy::Strict;
        (state.entries.clone(), policy)
    };
    let semaphore = std::sync::Arc::new(tokio::sync::Semaphore::new(MAX_CONCURRENT_URL_PROBES));
    join_all(
        entries
            .into_iter()
            .map(|entry| poll_entry(host, entry, now, semaphore.clone(), policy)),
    )
    .await;
    let wakes = {
        host.inner
            .bot
            .waits
            .lock()
            .expect("waits lock")
            .pending
            .iter()
            .filter(|wake| due(&wake.next_attempt_at, now))
            .cloned()
            .collect::<Vec<_>>()
    };
    for wake in wakes {
        deliver(host, wake, now).await;
    }
}
