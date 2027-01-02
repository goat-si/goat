//! Downloads of agent tabs and wait_for_download.
//!
//! The browser saves a download of a headless tab under a random name in a private folder of the tab's
//! browser context. Once it is complete and passed the checks it moves, under its cleaned name, to the
//! tab's own private folder and lives there as long as the tab. A program is cancelled before a byte is
//! kept, and so is anything past the size cap. Downloads of an attached Chrome tab are saved and checked
//! by the extension; here they are only noted.

use super::browser::Browser;
use super::download_filename::sanitize_download_filename;
use super::download_folder::TabFolder;
use super::network_record::recordable_url;
use super::ops_network::ReplyMask;
use super::outcome::{ok_value, refused};
use super::tab::{TabEntry, TabHandle};
use crate::screen::upload_guard::{agent_downloads_bucket, strip_verbatim};
use goat2_engine_api::vault_fence::HostFolder;
use serde_json::{Map, Value, json};
use std::collections::{HashMap, VecDeque};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::Duration;
use tokio::time::Instant;

pub(crate) const MAX_DOWNLOAD_BYTES: u64 = 100 * 1024 * 1024;
/// Downloads remembered per tab; the oldest one's file goes with it.
const MAX_RECORDS: usize = 16;
/// Downloads one tab may run at a time.
const MAX_ACTIVE: usize = 3;
const DEFAULT_WAIT_MS: u64 = 30_000;
const MAX_WAIT_MS: u64 = 120_000;
const POLL: Duration = Duration::from_millis(250);
const CANCEL_BUDGET: Duration = Duration::from_secs(5);
/// How long the extension may take to arm its download guard, and how long each arming lasts.
const ARM_BUDGET: Duration = Duration::from_secs(2);
const ARM_WINDOW: Duration = Duration::from_secs(30);

/// Program extensions an agent download never keeps (the desktop preview's list).
const BLOCKED_EXTENSIONS: &[&str] = &[
    "exe", "msi", "dmg", "pkg", "app", "sh", "bash", "zsh", "bat", "cmd", "ps1", "vbs", "vbe",
    "js", "mjs", "cjs", "jse", "scr", "jar", "apk", "hta", "com", "pif", "cpl", "reg", "lnk",
    "command", "tool", "workflow", "desktop", "appimage",
];

/// Whether a cleaned file name is a program's.
pub(crate) fn is_blocked_program(filename: &str) -> bool {
    filename.rsplit_once('.').is_some_and(|(_, ext)| {
        BLOCKED_EXTENSIONS
            .iter()
            .any(|blocked| ext.eq_ignore_ascii_case(blocked))
    })
}

/// Failure reason when verifying and hashing a completed download file on disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum DownloadVerifyError {
    TooLarge,
    UnsafeFile,
    Io,
}

/// Opens a regular download file without following symlinks (where supported by the OS),
/// enforces [`MAX_DOWNLOAD_BYTES`], and streams its SHA-256 digest in 64 KiB chunks.
/// Returns `(verified_bytes, lowercase_hex_sha256)`.
pub(crate) fn verify_and_hash_download_file(
    path: &Path,
) -> Result<(u64, String), DownloadVerifyError> {
    use sha2::{Digest as _, Sha256};
    use std::io::Read as _;

    #[cfg(unix)]
    let mut file = {
        use std::os::unix::fs::OpenOptionsExt as _;
        std::fs::OpenOptions::new()
            .read(true)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
            .open(path)
            .map_err(|err| {
                if err.raw_os_error() == Some(libc::ELOOP) {
                    DownloadVerifyError::UnsafeFile
                } else {
                    DownloadVerifyError::Io
                }
            })?
    };
    #[cfg(not(unix))]
    let mut file = {
        let link_meta = std::fs::symlink_metadata(path).map_err(|_| DownloadVerifyError::Io)?;
        if !link_meta.is_file() {
            return Err(DownloadVerifyError::UnsafeFile);
        }
        std::fs::File::open(path).map_err(|_| DownloadVerifyError::Io)?
    };

    let meta = file.metadata().map_err(|_| DownloadVerifyError::Io)?;
    if !meta.is_file() {
        return Err(DownloadVerifyError::UnsafeFile);
    }
    if meta.len() > MAX_DOWNLOAD_BYTES {
        return Err(DownloadVerifyError::TooLarge);
    }
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 64 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|_| DownloadVerifyError::Io)?;
        if n == 0 {
            break;
        }
        total = total.saturating_add(n as u64);
        if total > MAX_DOWNLOAD_BYTES {
            return Err(DownloadVerifyError::TooLarge);
        }
        hasher.update(&buf[..n]);
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for b in digest {
        use std::fmt::Write as _;
        let _ = write!(&mut hex, "{b:02x}");
    }
    Ok((total, hex))
}

/// Computes the lowercase hex SHA-256 digest of a regular, symlink-free file up to
/// [`MAX_DOWNLOAD_BYTES`].
pub(crate) fn compute_file_sha256(path: &Path) -> std::io::Result<String> {
    verify_and_hash_download_file(path)
        .map(|(_, sha)| sha)
        .map_err(|err| {
            let kind = match err {
                DownloadVerifyError::TooLarge => std::io::ErrorKind::InvalidData,
                DownloadVerifyError::UnsafeFile => std::io::ErrorKind::InvalidInput,
                DownloadVerifyError::Io => std::io::ErrorKind::Other,
            };
            std::io::Error::new(kind, "download file verification failed")
        })
}

/// Case-insensitive download filename matcher: `*`/`?` patterns match as a linear-time full glob;
/// plain strings match as a substring for compatibility with `waitFor({ download: { filename } })`.
pub(crate) fn matches_download_filename(filename: &str, pattern: &str) -> bool {
    let text: Vec<char> = filename.to_lowercase().chars().collect();
    let pat: Vec<char> = pattern.to_lowercase().chars().collect();
    if !pat.iter().any(|c| matches!(c, '*' | '?')) {
        return filename.to_lowercase().contains(&pattern.to_lowercase());
    }
    let (mut ti, mut pi) = (0usize, 0usize);
    let (mut star_pi, mut star_ti) = (None, 0usize);
    while ti < text.len() {
        if pi < pat.len() && (pat[pi] == '?' || pat[pi] == text[ti]) {
            ti += 1;
            pi += 1;
        } else if pi < pat.len() && pat[pi] == '*' {
            star_pi = Some(pi);
            pi += 1;
            star_ti = ti;
        } else if let Some(sp) = star_pi {
            pi = sp + 1;
            star_ti += 1;
            ti = star_ti;
        } else {
            return false;
        }
    }
    while pi < pat.len() && pat[pi] == '*' {
        pi += 1;
    }
    pi == pat.len()
}

/// The system's temporary folder. The browser takes an ordinary path, not a Windows verbatim one.
pub(super) fn temp_dir() -> std::io::Result<PathBuf> {
    let temp = std::fs::canonicalize(std::env::temp_dir())?;
    Ok(PathBuf::from(strip_verbatim(&temp.to_string_lossy())))
}

/// Where the browser saves. Agents behind the Vault fence do not see it, so they cannot change a file before GOAT has
/// checked it, and cannot send the browser elsewhere with a link.
fn incoming() -> std::io::Result<HostFolder> {
    HostFolder::new_in(&temp_dir()?, "goat2-dlin-")
}

/// The folder each browser context saves its downloads in, by context id.
#[derive(Default)]
pub(crate) struct ContextDownloads(Mutex<HashMap<String, Arc<HostFolder>>>);

impl ContextDownloads {
    fn get(&self, context: &str) -> Option<Arc<HostFolder>> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(context)
            .cloned()
    }

    fn all(&self) -> Vec<(String, Arc<HostFolder>)> {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|(id, dir)| (id.clone(), dir.clone()))
            .collect()
    }

    /// Forgets a disposed context and removes its folder.
    pub(crate) fn forget(&self, context: &str) {
        self.0
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .remove(context);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DownloadState {
    Running,
    Completed,
    Cancelled,
    Interrupted,
    BlockedExecutable,
    TooLarge,
}

impl DownloadState {
    fn wire(self) -> &'static str {
        match self {
            Self::Running => "progressing",
            Self::Completed => "completed",
            Self::Cancelled => "cancelled",
            Self::Interrupted => "interrupted",
            Self::BlockedExecutable => "blocked_executable",
            Self::TooLarge => "too_large",
        }
    }
}

#[derive(Clone, Debug)]
struct Download {
    id: String,
    /// The URL as it may be shown: no query values, credentials or payload.
    url: String,
    filename: String,
    mime: String,
    state: DownloadState,
    bytes: u64,
    path: Option<PathBuf>,
    sha256: Option<String>,
    /// The folder that holds only this file.
    folder: Option<PathBuf>,
    started: Instant,
    /// Already answered a wait.
    answered: bool,
}

/// The downloads one tab started.
#[derive(Default)]
pub(crate) struct TabDownloads {
    records: VecDeque<Download>,
    dir: Option<Arc<TabFolder>>,
    /// When the agent's latest action began: a wait answers only downloads started since.
    action_started: Option<Instant>,
    /// (cleaned file name, URL) of downloads an attached tab announced, until the extension reports them.
    announced: VecDeque<(String, String)>,
}

impl TabDownloads {
    pub(crate) fn note_action(&mut self, now: Instant) {
        self.action_started = Some(now);
    }

    fn running(&self) -> usize {
        self.records
            .iter()
            .filter(|d| d.state == DownloadState::Running)
            .count()
    }

    fn get_mut(&mut self, id: &str) -> Option<&mut Download> {
        self.records.iter_mut().find(|d| d.id == id)
    }

    /// Remembers a download; answers the folder of the oldest one when it had to go.
    fn push(&mut self, download: Download) -> Option<PathBuf> {
        let mut evicted = None;
        if self.records.len() >= MAX_RECORDS {
            let oldest = self
                .records
                .iter()
                .position(|d| d.state != DownloadState::Running)
                .unwrap_or(0);
            evicted = self.records.remove(oldest).and_then(|d| d.folder);
        }
        self.records.push_back(download);
        evicted
    }

    /// The finished downloads since the latest action that no wait answered yet, oldest first.
    fn finished(&self) -> Vec<Download> {
        self.records
            .iter()
            .filter(|d| d.state != DownloadState::Running && !d.answered)
            .filter(|d| self.action_started.is_none_or(|at| d.started >= at))
            .cloned()
            .collect()
    }
}

impl Download {
    /// The file name as a reply shows it.
    fn shown_name(&self, mask: &ReplyMask) -> String {
        mask.text(&crate::secrets::redact::redact_text(&self.filename))
    }

    /// Whether the filters of a wait pick this download. They see what a reply shows, so a miss never
    /// tells anything about a hidden value.
    fn is_wanted(&self, filename: Option<&str>, url: Option<&str>, mask: &ReplyMask) -> bool {
        filename.is_none_or(|wanted| matches_download_filename(&self.shown_name(mask), wanted))
            && url.is_none_or(|wanted| mask.text(&self.url).contains(wanted))
    }
}

/// Makes a new browser context save downloads in a folder of its own, named by their id. When the
/// browser refuses, downloads stay off (its default) and a wait says so.
pub(crate) async fn enable(browser: &Browser, context: &str, deadline: Instant) {
    let Ok(Ok(dir)) = tokio::task::spawn_blocking(incoming).await else {
        tracing::warn!("direct CDP: no private folder for downloads; they stay off");
        return;
    };
    // Known before the browser may announce a download.
    let path = dir.path().to_string_lossy().into_owned();
    browser
        .downloads
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .insert(context.to_owned(), Arc::new(dir));
    let enabled = browser
        .call_session(
            None,
            "Browser.setDownloadBehavior",
            json!({
                "behavior": "allowAndName",
                "browserContextId": context,
                "downloadPath": path,
                "eventsEnabled": true,
            }),
            deadline,
        )
        .await;
    if enabled.is_err() {
        browser.downloads.forget(context);
        tracing::warn!("direct CDP: the browser refused private downloads; they stay off");
    }
}

/// The tab a download belongs to. A link that opens a new tab only to download leaves that tab blank:
/// the download then counts for the tab that opened it.
fn owner(state: &super::browser::State, frame: Option<&str>) -> Option<String> {
    let tab_id = super::fetch_fence::resolve_browser_frame(state, frame).0?;
    let tab = state.tabs.get(&tab_id)?;
    if let Some(popup) = &tab.popup
        && !popup.adopted
        && matches!(tab.url.as_str(), "" | "about:blank")
        && let Some(opener) = &popup.opener
        && state.tabs.contains_key(opener)
    {
        return Some(opener.clone());
    }
    Some(tab_id)
}

/// A download id is a file name in the context's folder, so only a plain one is used.
fn plain_id(params: &Value) -> Option<&str> {
    params["guid"].as_str().filter(|id| {
        (1..=128).contains(&id.len()) && id.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-')
    })
}

/// Cancels a download in its context and removes what it wrote. Without a known context every context
/// is asked; a context answers only for its own downloads.
fn discard(browser: &Arc<Browser>, id: &str, context: Option<&str>) {
    let browser = browser.clone();
    let id = id.to_owned();
    let contexts = match context {
        Some(context) => browser
            .downloads
            .get(context)
            .map(|dir| (context.to_owned(), dir))
            .into_iter()
            .collect(),
        None => browser.downloads.all(),
    };
    tokio::spawn(async move {
        for (context, dir) in contexts {
            let _ = browser
                .call_session(
                    None,
                    "Browser.cancelDownload",
                    json!({"guid": id, "browserContextId": context}),
                    Instant::now() + CANCEL_BUDGET,
                )
                .await;
            for name in [id.clone(), format!("{id}.crdownload")] {
                let _ = tokio::fs::remove_file(dir.path().join(name)).await;
            }
        }
    });
}

/// `Browser.downloadWillBegin`.
pub(crate) fn on_begin(browser: &Arc<Browser>, params: &Value) {
    let Some(id) = plain_id(params) else {
        return;
    };
    let raw_url = params["url"].as_str().unwrap_or("");
    let filename = sanitize_download_filename(params["suggestedFilename"].as_str().unwrap_or(""));
    let url = recordable_url(raw_url).unwrap_or_default();
    let policy = (browser.policy)();
    let host_blocked = raw_url.starts_with("http") && policy.refusal(raw_url).is_some();
    let discarded = {
        let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
        let tab = owner(&state, params["frameId"].as_str()).and_then(|id| state.tabs.get_mut(&id));
        match tab {
            None => Some(None),
            Some(tab) => {
                let refused = if is_blocked_program(&filename) {
                    Some(DownloadState::BlockedExecutable)
                } else if host_blocked || tab.downloads.running() >= MAX_ACTIVE {
                    Some(DownloadState::Cancelled)
                } else {
                    None
                };
                let mime = tab.network.mime_of(&url).unwrap_or_default().to_owned();
                let evicted = tab.downloads.push(Download {
                    id: id.to_owned(),
                    url,
                    filename,
                    mime,
                    state: refused.unwrap_or(DownloadState::Running),
                    bytes: 0,
                    path: None,
                    sha256: None,
                    folder: None,
                    started: Instant::now(),
                    answered: false,
                });
                if let Some(folder) = evicted {
                    tokio::spawn(tokio::fs::remove_dir_all(folder));
                }
                tab.changed.notify_waiters();
                refused.map(|_| Some(tab.context.id.clone()))
            }
        }
    };
    if let Some(context) = discarded {
        discard(browser, id, context.as_deref());
    }
}

/// `Browser.downloadProgress`.
pub(crate) fn on_progress(browser: &Arc<Browser>, params: &Value) {
    let Some(id) = plain_id(params) else {
        return;
    };
    let size = |key: &str| params[key].as_f64().unwrap_or(0.0).max(0.0) as u64;
    let (total, received) = (size("totalBytes"), size("receivedBytes"));
    let step = params["state"].as_str().unwrap_or("");
    let mut state = browser.state.lock().unwrap_or_else(|e| e.into_inner());
    let Some(tab) = state
        .tabs
        .values_mut()
        .find(|t| t.downloads.records.iter().any(|d| d.id == id))
    else {
        drop(state);
        // Its tab is gone, or it was never accepted: it stops and nothing of it stays.
        if step != "canceled" {
            discard(browser, id, None);
        }
        return;
    };
    let context = tab.context.id.clone();
    let tab_id = tab.tab_id.clone();
    let changed = tab.changed.clone();
    let Some(download) = tab.downloads.get_mut(id) else {
        return;
    };
    if download.state != DownloadState::Running {
        drop(state);
        // Finished before the cancel reached the browser.
        if step == "completed" {
            discard(browser, id, Some(&context));
        }
        return;
    }
    download.bytes = received;
    if total.max(received) > MAX_DOWNLOAD_BYTES {
        download.state = DownloadState::TooLarge;
        drop(state);
        discard(browser, id, Some(&context));
        changed.notify_waiters();
        return;
    }
    match step {
        "canceled" => {
            download.state = DownloadState::Cancelled;
            drop(state);
            discard(browser, id, Some(&context));
            changed.notify_waiters();
        }
        "completed" => {
            let filename = download.filename.clone();
            drop(state);
            tokio::spawn(keep(
                browser.clone(),
                tab_id,
                context,
                id.to_owned(),
                filename,
            ));
        }
        _ => {}
    }
}

/// Moves a finished file into its own folder below `tab`; an error or a file past the cap leaves
/// nothing behind.
fn store(
    from: &Path,
    tab: &TabFolder,
    id: &str,
    filename: &str,
) -> Result<(PathBuf, PathBuf, u64, String), DownloadState> {
    let lost = |_| DownloadState::Interrupted;
    let meta = std::fs::symlink_metadata(from).map_err(lost)?;
    if !meta.is_file() {
        return Err(DownloadState::Interrupted);
    }
    if meta.len() > MAX_DOWNLOAD_BYTES {
        return Err(DownloadState::TooLarge);
    }
    let sha256 = compute_file_sha256(from).map_err(lost)?;
    // A folder that stays empty goes with the tab.
    tab.take(from, id, filename).map_err(lost)?;
    let folder = tab.path().join(id);
    let path = folder.join(filename);
    Ok((folder, path, meta.len(), sha256))
}

async fn keep(
    browser: Arc<Browser>,
    tab_id: String,
    context: String,
    id: String,
    filename: String,
) {
    let from = browser.downloads.get(&context);
    // The folder outlives the move even when the tab closes meanwhile, then it goes with this handle.
    let to = match browser.with_tab(&tab_id, |t| t.downloads.dir.clone()) {
        Some(Some(dir)) => Some(dir),
        Some(None) => tokio::task::spawn_blocking(TabFolder::create)
            .await
            .ok()
            .and_then(Result::ok)
            .and_then(|dir| {
                let dir = Arc::new(dir);
                browser.with_tab(&tab_id, |t| {
                    t.downloads.dir.get_or_insert_with(|| dir.clone()).clone()
                })
            }),
        None => None,
    };
    let stored = match (&from, &to) {
        (Some(from), Some(to)) => {
            let (from, to, id) = (from.path().join(&id), to.clone(), id.clone());
            tokio::task::spawn_blocking(move || store(&from, &to, &id, &filename))
                .await
                .unwrap_or(Err(DownloadState::Interrupted))
        }
        _ => Err(DownloadState::Interrupted),
    };
    if stored.is_err() {
        discard(&browser, &id, Some(&context));
    }
    browser.with_tab(&tab_id, |t| {
        if let Some(download) = t.downloads.get_mut(&id) {
            match stored {
                Ok((folder, path, bytes, sha256)) => {
                    download.state = DownloadState::Completed;
                    download.folder = Some(folder);
                    download.path = Some(path);
                    download.sha256 = Some(sha256);
                    download.bytes = bytes;
                }
                Err(state) => download.state = state,
            }
        }
        t.changed.notify_waiters();
    });
}

/// An attached tab's page began a download: its URL, which the extension's report does not carry.
pub(crate) fn on_external_begin(tab: &mut TabEntry, params: &Value) {
    let name = sanitize_download_filename(params["suggestedFilename"].as_str().unwrap_or(""));
    let Some(url) = params["url"].as_str().and_then(recordable_url) else {
        return;
    };
    if tab.downloads.announced.len() >= MAX_RECORDS {
        tab.downloads.announced.pop_front();
    }
    tab.downloads.announced.push_back((name, url));
}

/// A download the Chrome extension reports for an attached tab. The file is the extension's: it is
/// never moved or removed here.
pub(crate) fn observe_external(
    tab: &mut TabEntry,
    id: &str,
    raw_filename: &str,
    state: &str,
    mime: Option<&str>,
    total: Option<u64>,
) {
    let filename = sanitize_download_filename(raw_filename);
    let bytes = total.unwrap_or(0);
    let state = if is_blocked_program(&filename) {
        DownloadState::BlockedExecutable
    } else if bytes > MAX_DOWNLOAD_BYTES {
        DownloadState::TooLarge
    } else {
        match state {
            "complete" => DownloadState::Completed,
            "interrupted" => DownloadState::Interrupted,
            "blocked_executable" => DownloadState::BlockedExecutable,
            _ => DownloadState::Running,
        }
    };
    let path = PathBuf::from(raw_filename);
    let path = (state == DownloadState::Completed && path.is_absolute()).then_some(path);
    let mime: String = mime.unwrap_or_default().chars().take(128).collect();
    let id = format!("chrome-{id}");
    if let Some(known) = tab.downloads.get_mut(&id) {
        if known.state == DownloadState::Running {
            known.state = state;
            known.path = path;
            known.filename = filename;
            known.bytes = bytes.max(known.bytes);
            if !mime.is_empty() {
                known.mime = mime;
            }
        }
    } else {
        let announced = &mut tab.downloads.announced;
        let url = announced
            .iter()
            .position(|(name, _)| *name == filename)
            .and_then(|at| announced.remove(at))
            .map(|(_, url)| url)
            .unwrap_or_default();
        // The extension owns these files, so there is never a folder to remove.
        let _ = tab.downloads.push(Download {
            id,
            url,
            filename,
            mime,
            state,
            bytes,
            path,
            sha256: None,
            folder: None,
            started: Instant::now(),
            answered: false,
        });
    }
    tab.changed.notify_waiters();
}

/// Asks the Chrome extension to watch the tab's downloads while a wait runs. It watches only then: the
/// guard also redirects where the person's Chrome saves files.
async fn arm_extension(handle: &TabHandle, external: i64, left: Duration) -> bool {
    let thread = handle
        .with_tab(|t| t.thread_key.clone())
        .unwrap_or_default();
    let window = left.min(ARM_WINDOW).as_millis() as u64;
    handle
        .browser
        .lifecycle()
        .arm_download_guard(
            external,
            &agent_downloads_bucket(&thread),
            window,
            (Instant::now() + ARM_BUDGET).min(handle.deadline),
        )
        .await
        .is_ok()
}

/// wait_for_download: answers the next download the tab started since the agent's latest action. It runs
/// beside the tab's other calls, so a person can take the tab and an action can start the download while
/// it waits.
pub(crate) async fn wait(handle: &TabHandle, request: &Map<String, Value>) -> Value {
    let wanted = |key: &str| match request.get(key) {
        None => Some(None),
        Some(v) => v.as_str().filter(|s| !s.is_empty()).map(Some),
    };
    let timeout = match request.get("timeoutMs") {
        None => Some(DEFAULT_WAIT_MS),
        Some(v) => v.as_u64().filter(|ms| *ms <= MAX_WAIT_MS),
    };
    let (Some(filename), Some(url), Some(timeout)) =
        (wanted("filename"), wanted("urlIncludes"), timeout)
    else {
        return refused("params_not_allowed");
    };
    let Some(context) = handle.with_tab(|t| t.context.id.clone()) else {
        return refused("tab_closed");
    };
    if handle.external_tab_id.is_none() && handle.browser.downloads.get(&context).is_none() {
        return refused("unsupported_op");
    }
    let until = (Instant::now() + Duration::from_millis(timeout)).min(handle.deadline);
    let mut arm_again = Instant::now();
    loop {
        let Some((found, changed, held)) = handle.with_tab(|t| {
            (
                t.downloads.finished(),
                t.changed.clone(),
                t.live.active
                    || matches!(
                        t.lifecycle_state,
                        super::tab::TabLifecycleState::UserInControl { .. }
                    ),
            )
        }) else {
            return refused("tab_closed");
        };
        if held {
            return refused("user_in_control");
        }
        if !found.is_empty() {
            // The page may be busy (a dialog, a navigation): its values are asked for until time is up.
            match ReplyMask::read(handle).await {
                Some(mask) => {
                    let wanted = found
                        .into_iter()
                        .find(|d| d.is_wanted(filename, url, &mask));
                    if let Some(wanted) = wanted {
                        match answer(handle, wanted, &mask).await {
                            Some(reply) => return reply,
                            None => continue,
                        }
                    }
                }
                None if Instant::now() >= until => return refused("redaction_refused"),
                None => {}
            }
        }
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return ok_value(json!({"status": "timeout", "met": false}), false);
        }
        if let Some(external) = handle.external_tab_id
            && Instant::now() >= arm_again
        {
            if !arm_extension(handle, external, left).await {
                return refused("unavailable");
            }
            arm_again = Instant::now() + ARM_WINDOW / 2;
        }
        let _ = tokio::time::timeout(left.min(POLL), changed.notified()).await;
    }
}

/// The reply for a finished download, which then answers no other wait; None when another wait answered
/// it first or the tab closed. A file whose name holds a value the tab knows is renamed, so its path can
/// be shown.
async fn answer(handle: &TabHandle, download: Download, mask: &ReplyMask) -> Option<Value> {
    let dir = handle
        .with_tab(|t| {
            let known = t.downloads.get_mut(&download.id)?;
            (!std::mem::replace(&mut known.answered, true)).then(|| t.downloads.dir.clone())
        })
        .flatten()?;
    let shown_name = download.shown_name(mask);
    let mut path = download.path.clone();
    if shown_name != download.filename
        && let (Some(dir), Some(folder), Some(from)) = (dir, &download.folder, &download.path)
    {
        let ext = from
            .extension()
            .map(|e| format!(".{}", e.to_string_lossy()))
            .filter(|e| mask.text(e) == *e)
            .unwrap_or_default();
        let name = format!("download{ext}");
        let to = folder.join(&name);
        let (id, filename) = (download.id.clone(), download.filename.clone());
        let renamed = tokio::task::spawn_blocking(move || dir.rename(&id, &filename, &name)).await;
        path = matches!(renamed, Ok(Ok(()))).then_some(to);
    } else if shown_name != download.filename {
        path = None;
    }
    let mut blocked_reason = match download.state {
        DownloadState::BlockedExecutable => Some("blocked_executable"),
        DownloadState::TooLarge => Some("too_large"),
        _ => None,
    };
    let mut state_wire = download.state.wire();
    let mut bytes = download.bytes;
    let (path, sha256) = if blocked_reason.is_some() || download.state != DownloadState::Completed {
        (String::new(), String::new())
    } else if let Some(sha) = download.sha256 {
        (
            path.map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default(),
            sha,
        )
    } else if let Some(p) = path.clone() {
        let p_for_hash = p.clone();
        match tokio::task::spawn_blocking(move || verify_and_hash_download_file(&p_for_hash)).await
        {
            Ok(Ok((disk_bytes, sha))) => {
                bytes = bytes.max(disk_bytes);
                (p.to_string_lossy().into_owned(), sha)
            }
            Ok(Err(DownloadVerifyError::TooLarge)) => {
                blocked_reason = Some("too_large");
                state_wire = DownloadState::TooLarge.wire();
                (String::new(), String::new())
            }
            _ => {
                blocked_reason = Some("verification_failed");
                state_wire = DownloadState::Interrupted.wire();
                (String::new(), String::new())
            }
        }
    } else {
        blocked_reason = Some("verification_failed");
        state_wire = DownloadState::Interrupted.wire();
        (String::new(), String::new())
    };
    let mut dl = json!({
        "filename": shown_name,
        "suggestedFilename": shown_name,
        "path": path,
        "bytes": bytes,
        "mimeType": mask.text(&download.mime),
        "sha256": sha256,
        "state": state_wire,
        "url": mask.text(&download.url),
    });
    if let Some(reason) = blocked_reason {
        dl["blockedReason"] = json!(reason);
    }
    Some(ok_value(
        json!({
            "status": "met",
            "met": true,
            "download": dl,
        }),
        false,
    ))
}

#[cfg(test)]
#[path = "ops_download_tests.rs"]
mod tests;
