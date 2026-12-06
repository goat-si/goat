//! Structured `host.jsonl` diagnostic ring buffer, `20 MiB × 6` rotating file writer,
//! and `tracing_subscriber::Layer` bridge.
//!
//! All messages and structured field values are scrubbed through `goat2_secret_redaction`
//! before they enter the in-memory ring buffer or reach disk.

use std::cell::Cell;
use std::collections::VecDeque;
use std::fmt;
use std::fs::{self, File, OpenOptions};
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use serde_json::{Map, Value};
use tracing::field::{Field, Visit};
use tracing_subscriber::Layer;
use tracing_subscriber::layer::Context;

use crate::util::now_rfc3339;

/// Maximum size of the active `host.jsonl` file and each rotated archive (20 MiB).
pub const HOST_LOG_MAX_BYTES: u64 = 20 * 1024 * 1024;
/// Total number of `host.jsonl` files retained on disk (1 active + 5 rotated archives:
/// `host.jsonl` and `host.jsonl.1`..`host.jsonl.5`, capping disk use at 20 MiB × 6 = 120 MiB).
pub const HOST_LOG_MAX_FILES: usize = 6;
/// Default number of structured entries retained in memory for diagnostic snapshots.
pub const DEFAULT_RING_CAPACITY: usize = 512;
/// Initial cooldown before retrying to reopen `host.jsonl` after a transient I/O or rotation error.
const DEFAULT_REOPEN_BACKOFF_BASE: Duration = Duration::from_secs(1);
/// Maximum exponential backoff interval between reopen retries.
const DEFAULT_REOPEN_BACKOFF_MAX: Duration = Duration::from_secs(30);

static GLOBAL_HOST_LOG: OnceLock<(PathBuf, HostLogWriter)> = OnceLock::new();

thread_local! {
    static IN_HOST_LOG_LAYER: Cell<bool> = const { Cell::new(false) };
}

/// Path of the `index`-th rotated archive for `path` (`<path>.<index>`, for `index >= 1`).
pub fn rotated_log_path(path: &Path, index: usize) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(format!(".{index}"));
    name.into()
}

/// Severity level for structured host diagnostic log entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum HostLogLevel {
    Debug,
    Info,
    Warn,
    Error,
}

impl HostLogLevel {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Debug => "debug",
            Self::Info => "info",
            Self::Warn => "warn",
            Self::Error => "error",
        }
    }

    /// Map a `tracing::Level` onto the structured host log severity level.
    pub fn from_tracing(level: &tracing::Level) -> Self {
        match *level {
            tracing::Level::ERROR => Self::Error,
            tracing::Level::WARN => Self::Warn,
            tracing::Level::INFO => Self::Info,
            tracing::Level::DEBUG | tracing::Level::TRACE => Self::Debug,
        }
    }
}

/// One redacted structured diagnostic log entry.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogEntry {
    pub at: String,
    pub level: HostLogLevel,
    pub category: String,
    pub message: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub fields: Option<Value>,
}

/// Runtime statistics for `host.jsonl` and its in-memory ring buffer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HostLogStats {
    pub path: String,
    pub ring_len: usize,
    pub ring_capacity: usize,
    pub total_written: u64,
    pub dropped_on_error: u64,
    pub current_file_bytes: u64,
    pub rotated_file_bytes: u64,
}

struct FileState {
    handle: Option<(File, u64)>,
    total_written: u64,
    dropped_on_error: u64,
    last_reopen_attempt: Option<Instant>,
    reopen_failures: u32,
}

#[cfg(test)]
type BeforeRotateHook = Arc<dyn Fn(bool) + Send + Sync>;

struct Inner {
    path: PathBuf,
    max_bytes: u64,
    max_files: usize,
    ring_capacity: usize,
    reopen_backoff_base: Duration,
    reopen_backoff_max: Duration,
    ring: Mutex<VecDeque<HostLogEntry>>,
    file: Mutex<FileState>,
    #[cfg(test)]
    before_rotate: Mutex<Option<BeforeRotateHook>>,
}

impl Inner {
    fn reopen_backoff(&self, failures: u32) -> Duration {
        if failures == 0 {
            return Duration::ZERO;
        }
        let shift = failures.saturating_sub(1).min(16);
        let factor = 1u32 << shift;
        self.reopen_backoff_base
            .saturating_mul(factor)
            .min(self.reopen_backoff_max)
    }
}

/// Thread-safe, clonable writer for `<data_dir>/logs/host.jsonl` and its recent-entry ring.
#[derive(Clone)]
pub struct HostLogWriter {
    inner: Arc<Inner>,
}

impl HostLogWriter {
    /// Open `<data_dir>/logs/host.jsonl` with default `20 MiB × 6` rotation and ring capacity.
    pub fn open(data_dir: &Path) -> io::Result<Self> {
        Self::open_with_rotation(
            data_dir,
            HOST_LOG_MAX_BYTES,
            HOST_LOG_MAX_FILES,
            DEFAULT_RING_CAPACITY,
        )
    }

    /// Open `<data_dir>/logs/host.jsonl` with explicit file byte cap and in-memory ring capacity,
    /// retaining [`HOST_LOG_MAX_FILES`] total files (active + rotated archives).
    pub fn open_capped(data_dir: &Path, max_bytes: u64, ring_capacity: usize) -> io::Result<Self> {
        Self::open_with_rotation(data_dir, max_bytes, HOST_LOG_MAX_FILES, ring_capacity)
    }

    /// Open `<data_dir>/logs/host.jsonl` with explicit per-file byte cap, total file count
    /// (`max_files >= 1`, including the active file), and in-memory ring capacity.
    pub fn open_with_rotation(
        data_dir: &Path,
        max_bytes: u64,
        max_files: usize,
        ring_capacity: usize,
    ) -> io::Result<Self> {
        let dir = data_dir.join("logs");
        let path = dir.join("host.jsonl");
        let (file, len) = open_host_log_file(&path)?;
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                max_bytes,
                max_files: max_files.max(1),
                ring_capacity,
                reopen_backoff_base: DEFAULT_REOPEN_BACKOFF_BASE,
                reopen_backoff_max: DEFAULT_REOPEN_BACKOFF_MAX,
                ring: Mutex::new(VecDeque::with_capacity(ring_capacity.min(1024))),
                file: Mutex::new(FileState {
                    handle: Some((file, len)),
                    total_written: 0,
                    dropped_on_error: 0,
                    last_reopen_attempt: None,
                    reopen_failures: 0,
                }),
                #[cfg(test)]
                before_rotate: Mutex::new(None),
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn open_with_rotation_and_backoff(
        data_dir: &Path,
        max_bytes: u64,
        max_files: usize,
        ring_capacity: usize,
        reopen_backoff_base: Duration,
        reopen_backoff_max: Duration,
    ) -> io::Result<Self> {
        let dir = data_dir.join("logs");
        let path = dir.join("host.jsonl");
        let (file, len) = open_host_log_file(&path)?;
        Ok(Self {
            inner: Arc::new(Inner {
                path,
                max_bytes,
                max_files: max_files.max(1),
                ring_capacity,
                reopen_backoff_base,
                reopen_backoff_max,
                ring: Mutex::new(VecDeque::with_capacity(ring_capacity.min(1024))),
                file: Mutex::new(FileState {
                    handle: Some((file, len)),
                    total_written: 0,
                    dropped_on_error: 0,
                    last_reopen_attempt: None,
                    reopen_failures: 0,
                }),
                before_rotate: Mutex::new(None),
            }),
        })
    }

    #[cfg(test)]
    pub(crate) fn set_before_rotate_hook(&self, hook: Option<BeforeRotateHook>) {
        *self
            .inner
            .before_rotate
            .lock()
            .unwrap_or_else(|e| e.into_inner()) = hook;
    }

    /// Register the process-wide `HostLogWriter` installed by `main` for `data_dir` so
    /// [`Self::shared_or_open`] reuses the exact same ring buffer and file handle instead of
    /// racing on rotation.
    pub fn install_global(data_dir: &Path, writer: Self) {
        let key = canonical_data_dir(data_dir);
        let _ = GLOBAL_HOST_LOG.set((key, writer));
    }

    /// Reuse the installed global writer when `data_dir` matches it, otherwise open a fresh writer.
    pub fn shared_or_open(data_dir: &Path) -> io::Result<Self> {
        if let Some((installed_dir, writer)) = GLOBAL_HOST_LOG.get() {
            let requested = canonical_data_dir(data_dir);
            if *installed_dir == requested {
                return Ok(writer.clone());
            }
        }
        Self::open(data_dir)
    }

    /// Path to the active `host.jsonl` file.
    pub fn path(&self) -> &Path {
        &self.inner.path
    }

    /// Maximum bytes per individual log file.
    pub fn max_bytes(&self) -> u64 {
        self.inner.max_bytes
    }

    /// Maximum total log files retained (active file + rotated archives).
    pub fn max_files(&self) -> usize {
        self.inner.max_files
    }

    /// Build a `tracing_subscriber::Layer` that forwards tracing events into this writer.
    pub fn tracing_layer(&self) -> HostLogLayer {
        HostLogLayer::new(self.clone())
    }

    /// Record a diagnostic entry after redacting secrets in `category`, `message`, and `fields`.
    pub fn record(
        &self,
        level: HostLogLevel,
        category: impl AsRef<str>,
        message: impl AsRef<str>,
        fields: Option<Value>,
    ) {
        let redacted_category = crate::auth::client_tokens::redact_client_tokens(
            &goat2_secret_redaction::redact_text(category.as_ref()),
        );
        let redacted_message = crate::auth::client_tokens::redact_client_tokens(
            &goat2_secret_redaction::redact_text(message.as_ref()),
        );
        let redacted_fields = fields.map(|mut value| {
            goat2_secret_redaction::redact_json_credentials(&mut value);
            crate::auth::client_tokens::redact_client_tokens_value(&mut value);
            value
        });

        let entry = HostLogEntry {
            at: now_rfc3339(),
            level,
            category: redacted_category,
            message: redacted_message,
            fields: redacted_fields,
        };

        if self.inner.ring_capacity > 0 {
            let mut ring = self.inner.ring.lock().unwrap_or_else(|e| e.into_inner());
            ring.push_back(entry.clone());
            while ring.len() > self.inner.ring_capacity {
                ring.pop_front();
            }
        }

        let mut line = match serde_json::to_string(&entry) {
            Ok(serialized) => serialized,
            Err(_) => {
                let mut state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
                state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                return;
            }
        };
        line.push('\n');
        let add = line.len() as u64;

        let mut state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
        if add > self.inner.max_bytes {
            state.dropped_on_error = state.dropped_on_error.saturating_add(1);
            return;
        }

        // Recover cleanly from transient disk/rotation errors with bounded exponential backoff
        // instead of permanently disabling disk logging when `state.handle` becomes `None`.
        if state.handle.is_none() {
            let now = Instant::now();
            if let Some(last) = state.last_reopen_attempt {
                let delay = self.inner.reopen_backoff(state.reopen_failures);
                if now.saturating_duration_since(last) < delay {
                    state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                    return;
                }
            }
            state.last_reopen_attempt = Some(now);
            match open_host_log_file(&self.inner.path) {
                Ok((file, len)) => {
                    state.handle = Some((file, len));
                }
                Err(_) => {
                    state.reopen_failures = state.reopen_failures.saturating_add(1);
                    state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                    return;
                }
            }
        }

        let current_len = state.handle.as_ref().map_or(0, |(_, len)| *len);
        let needs_rotation = current_len.saturating_add(add) > self.inner.max_bytes;
        if needs_rotation {
            // Drop the open file handle BEFORE renaming or removing `host.jsonl` during rotation
            // so Windows never hits `STATUS_DELETE_PENDING` / sharing violations on reopen.
            state.handle = None;
            #[cfg(test)]
            if let Some(hook) = self
                .inner
                .before_rotate
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .as_ref()
                .cloned()
            {
                hook(state.handle.is_some());
            }
        }

        match rotate_host_logs(
            &self.inner.path,
            current_len,
            add,
            self.inner.max_bytes,
            self.inner.max_files,
        ) {
            Err(_) => {
                state.handle = None;
                state.last_reopen_attempt = Some(Instant::now());
                state.reopen_failures = state.reopen_failures.saturating_add(1);
                state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                return;
            }
            Ok(true) => match open_host_log_file(&self.inner.path) {
                Ok((fresh, len)) => {
                    state.handle = Some((fresh, len));
                }
                Err(_) => {
                    state.handle = None;
                    state.last_reopen_attempt = Some(Instant::now());
                    state.reopen_failures = state.reopen_failures.saturating_add(1);
                    state.dropped_on_error = state.dropped_on_error.saturating_add(1);
                    return;
                }
            },
            Ok(false) => {}
        }

        let write_ok = if let Some((file, len)) = state.handle.as_mut() {
            if file.write_all(line.as_bytes()).is_ok() {
                *len = len.saturating_add(add);
                true
            } else {
                false
            }
        } else {
            false
        };

        if write_ok {
            state.total_written = state.total_written.saturating_add(1);
            state.reopen_failures = 0;
            state.last_reopen_attempt = None;
        } else {
            state.handle = None;
            state.last_reopen_attempt = Some(Instant::now());
            state.reopen_failures = state.reopen_failures.saturating_add(1);
            state.dropped_on_error = state.dropped_on_error.saturating_add(1);
        }
    }

    /// Return the matching tail of in-memory log entries in chronological order (oldest to newest),
    /// capped at `limit`.
    pub fn recent(
        &self,
        limit: usize,
        min_level: Option<HostLogLevel>,
        category: Option<&str>,
    ) -> Vec<HostLogEntry> {
        if limit == 0 {
            return Vec::new();
        }
        let ring = self.inner.ring.lock().unwrap_or_else(|e| e.into_inner());
        let mut matched: Vec<HostLogEntry> = ring
            .iter()
            .rev()
            .filter(|entry| min_level.is_none_or(|min| entry.level >= min))
            .filter(|entry| category.is_none_or(|cat| entry.category == cat))
            .take(limit)
            .cloned()
            .collect();
        matched.reverse();
        matched
    }

    /// Snapshot current ring and file statistics across the active log and all rotated archives.
    pub fn stats(&self) -> HostLogStats {
        let ring_len = self
            .inner
            .ring
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .len();
        let (total_written, dropped_on_error, tracked_len) = {
            let state = self.inner.file.lock().unwrap_or_else(|e| e.into_inner());
            (
                state.total_written,
                state.dropped_on_error,
                state.handle.as_ref().map_or(0, |(_, len)| *len),
            )
        };
        let current_file_bytes = fs::symlink_metadata(&self.inner.path)
            .ok()
            .filter(|m| m.is_file())
            .map(|m| m.len())
            .unwrap_or(tracked_len);
        let max_archives = self.inner.max_files.saturating_sub(1);
        let mut rotated_file_bytes = 0u64;
        for index in 1..=max_archives {
            if let Ok(meta) = fs::symlink_metadata(rotated_log_path(&self.inner.path, index))
                && meta.is_file()
            {
                rotated_file_bytes = rotated_file_bytes.saturating_add(meta.len());
            }
        }
        HostLogStats {
            path: self.inner.path.display().to_string(),
            ring_len,
            ring_capacity: self.inner.ring_capacity,
            total_written,
            dropped_on_error,
            current_file_bytes,
            rotated_file_bytes,
        }
    }
}

/// `tracing_subscriber::Layer` that records host tracing events into [`HostLogWriter`].
///
/// Uses a thread-local re-entrancy guard so events emitted while writing or redacting can never
/// recurse or deadlock on the writer mutexes.
#[derive(Clone)]
pub struct HostLogLayer {
    writer: HostLogWriter,
}

impl HostLogLayer {
    pub fn new(writer: HostLogWriter) -> Self {
        Self { writer }
    }
}

impl<S: tracing::Subscriber> Layer<S> for HostLogLayer {
    fn on_event(&self, event: &tracing::Event<'_>, _ctx: Context<'_, S>) {
        struct ReentrancyGuard;
        impl Drop for ReentrancyGuard {
            fn drop(&mut self) {
                IN_HOST_LOG_LAYER.with(|flag| flag.set(false));
            }
        }

        let already_inside = IN_HOST_LOG_LAYER.with(|flag| {
            if flag.get() {
                true
            } else {
                flag.set(true);
                false
            }
        });
        if already_inside {
            return;
        }
        let _guard = ReentrancyGuard;

        let meta = event.metadata();
        let level = HostLogLevel::from_tracing(meta.level());
        let category = meta.target();

        let mut visitor = EventFieldVisitor::default();
        event.record(&mut visitor);

        let message = visitor.message.unwrap_or_else(|| meta.name().to_owned());
        let fields = (!visitor.fields.is_empty()).then_some(Value::Object(visitor.fields));

        self.writer.record(level, category, message, fields);
    }
}

#[derive(Default)]
struct EventFieldVisitor {
    message: Option<String>,
    fields: Map<String, Value>,
}

impl EventFieldVisitor {
    fn insert(&mut self, field: &Field, value: Value) {
        if field.name() == "message" {
            let text = match value {
                Value::String(s) => s,
                other => other.to_string(),
            };
            self.message = Some(text);
        } else {
            self.fields.insert(field.name().to_owned(), value);
        }
    }
}

impl Visit for EventFieldVisitor {
    fn record_f64(&mut self, field: &Field, value: f64) {
        let val = serde_json::Number::from_f64(value)
            .map(Value::Number)
            .unwrap_or_else(|| Value::String(value.to_string()));
        self.insert(field, val);
    }

    fn record_i64(&mut self, field: &Field, value: i64) {
        self.insert(field, Value::from(value));
    }

    fn record_u64(&mut self, field: &Field, value: u64) {
        self.insert(field, Value::from(value));
    }

    fn record_i128(&mut self, field: &Field, value: i128) {
        self.insert(field, Value::String(value.to_string()));
    }

    fn record_u128(&mut self, field: &Field, value: u128) {
        self.insert(field, Value::String(value.to_string()));
    }

    fn record_bool(&mut self, field: &Field, value: bool) {
        self.insert(field, Value::Bool(value));
    }

    fn record_str(&mut self, field: &Field, value: &str) {
        self.insert(field, Value::String(value.to_owned()));
    }

    fn record_error(&mut self, field: &Field, value: &(dyn std::error::Error + 'static)) {
        self.insert(field, Value::String(value.to_string()));
    }

    fn record_debug(&mut self, field: &Field, value: &dyn fmt::Debug) {
        self.insert(field, Value::String(format!("{value:?}")));
    }
}

fn canonical_data_dir(data_dir: &Path) -> PathBuf {
    fs::canonicalize(data_dir).unwrap_or_else(|_| data_dir.to_path_buf())
}

#[cfg(unix)]
fn ensure_host_log_dir(dir: &Path) -> io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, OpenOptionsExt, PermissionsExt};

    match fs::symlink_metadata(dir) {
        Ok(meta) => {
            if meta.file_type().is_symlink() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "host log directory must not be a symlink",
                ));
            }
            if !meta.is_dir() {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "host log directory path is not a directory",
                ));
            }
        }
        Err(err) if err.kind() == io::ErrorKind::NotFound => {
            fs::DirBuilder::new()
                .recursive(true)
                .mode(0o700)
                .create(dir)?;
        }
        Err(err) => return Err(err),
    }

    // Open `logs/` with O_NOFOLLOW | O_DIRECTORY and tighten via fchmod so pre-existing 0755
    // directories are locked down without ever following a symlink.
    let dir_handle = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_DIRECTORY)
        .open(dir)?;
    let dir_mode = dir_handle.metadata()?.permissions().mode() & 0o777;
    if dir_mode != 0o700 {
        dir_handle.set_permissions(fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

#[cfg(not(unix))]
fn ensure_host_log_dir(dir: &Path) -> io::Result<()> {
    fs::create_dir_all(dir)
}

fn open_host_log_file(path: &Path) -> io::Result<(File, u64)> {
    if let Some(parent) = path.parent()
        && !parent.as_os_str().is_empty()
    {
        ensure_host_log_dir(parent)?;
    }
    let mut options = OpenOptions::new();
    options.create(true).append(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options
            .mode(0o600)
            .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    let file = options.open(path)?;
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "host log path must be a regular file",
        ));
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        if meta.permissions().mode() & 0o777 != 0o600 {
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
    }
    Ok((file, meta.len()))
}

#[cfg(unix)]
fn tighten_regular_archive_perms(path: &Path, meta: &fs::Metadata) -> io::Result<()> {
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};

    if meta.permissions().mode() & 0o777 == 0o600 {
        return Ok(());
    }
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK)
        .open(path)?;
    if !file.metadata()?.is_file() {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "rotated log archive slot must be a regular file",
        ));
    }
    file.set_permissions(fs::Permissions::from_mode(0o600))
}

#[cfg(not(unix))]
fn tighten_regular_archive_perms(_path: &Path, _meta: &fs::Metadata) -> io::Result<()> {
    Ok(())
}

fn ensure_not_symlink_or_dir(path: &Path, label: &str) -> io::Result<Option<fs::Metadata>> {
    match fs::symlink_metadata(path) {
        Ok(meta) if meta.file_type().is_symlink() => Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("{label} is a symlink"),
        )),
        Ok(meta) if meta.is_dir() => Err(io::Error::new(
            io::ErrorKind::IsADirectory,
            format!("{label} is a directory"),
        )),
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Ensure `path` (currently `current_len` bytes) has room for `add` bytes under a `max_bytes`
/// per-file cap and `max_files` total files (`path` plus `path.1`..`path.<max_files-1>`).
///
/// Returns `Ok(true)` when rotation occurred and the caller must reopen `path` fresh, or
/// `Ok(false)` when the record fits in the active file.
fn rotate_host_logs(
    path: &Path,
    current_len: u64,
    add: u64,
    max_bytes: u64,
    max_files: usize,
) -> io::Result<bool> {
    if add > max_bytes {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "the log record is larger than the log's cap",
        ));
    }

    let gone = |r: io::Result<()>| match r {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    };

    let max_archives = max_files.saturating_sub(1);
    let needs_rotation = current_len.saturating_add(add) > max_bytes;

    // Clean any oversized archive files before deciding whether to rotate.
    for index in 1..=max_archives {
        let archive = rotated_log_path(path, index);
        if let Ok(meta) = fs::symlink_metadata(&archive) {
            if meta.file_type().is_symlink() {
                if needs_rotation {
                    return Err(io::Error::new(
                        io::ErrorKind::InvalidInput,
                        "rotated log archive slot is a symlink",
                    ));
                }
            } else if meta.is_dir() {
                // Fail closed when an archive slot is blocked by a directory instead of
                // silently renaming or removing unexpected directories.
                if needs_rotation {
                    return Err(io::Error::new(
                        io::ErrorKind::IsADirectory,
                        "rotated log archive slot is a directory",
                    ));
                }
            } else if meta.len() > max_bytes {
                gone(fs::remove_file(&archive))?;
            }
        }
    }

    if !needs_rotation {
        return Ok(false);
    }

    ensure_not_symlink_or_dir(path, "host log path")?;

    if max_archives == 0 {
        gone(fs::remove_file(path))?;
        return Ok(true);
    }

    // Remove the oldest archive slot (`<path>.<max_archives>`).
    let oldest = rotated_log_path(path, max_archives);
    if ensure_not_symlink_or_dir(&oldest, "rotated log archive slot")?.is_some() {
        gone(fs::remove_file(&oldest))?;
    }

    // Shift `<path>.<i-1>` -> `<path>.<i>` from oldest down to `.1` -> `.2`.
    for index in (2..=max_archives).rev() {
        let src = rotated_log_path(path, index - 1);
        let dst = rotated_log_path(path, index);
        if let Some(src_meta) = ensure_not_symlink_or_dir(&src, "rotated log archive slot")? {
            tighten_regular_archive_perms(&src, &src_meta)?;
            let _ = ensure_not_symlink_or_dir(&dst, "rotated log archive slot")?;
            gone(fs::rename(&src, &dst))?;
        }
    }

    let first_archive = rotated_log_path(path, 1);
    let _ = ensure_not_symlink_or_dir(&first_archive, "rotated log archive slot")?;
    if current_len > max_bytes {
        gone(fs::remove_file(path))?;
    } else {
        gone(fs::rename(path, &first_archive))?;
    }

    Ok(true)
}

#[cfg(all(test, unix))]
mod unit_tests {
    use super::*;
    use std::os::unix::fs::{PermissionsExt, symlink};

    #[test]
    fn host_log_enforces_unix_0700_dir_and_0600_file_perms_across_rotation() {
        let root = tempfile::tempdir().unwrap();
        let data_dir = root.path().join("shared-data-dir");
        fs::create_dir_all(&data_dir).unwrap();
        fs::set_permissions(&data_dir, fs::Permissions::from_mode(0o755)).unwrap();

        let writer = HostLogWriter::open_with_rotation(&data_dir, 400, 4, 16).unwrap();
        for i in 0..12 {
            writer.record(
                HostLogLevel::Info,
                "perms",
                format!("perm-check-entry-{i:02}-padding-text-to-rotate"),
                None,
            );
        }

        let logs_dir = data_dir.join("logs");
        let dir_mode = fs::symlink_metadata(&logs_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            dir_mode & 0o077,
            0,
            "logs/ must deny group/other access (0700), got {dir_mode:o}"
        );
        assert_eq!(
            dir_mode, 0o700,
            "logs/ mode should be 0700, got {dir_mode:o}"
        );

        let active_mode = fs::symlink_metadata(writer.path())
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            active_mode & 0o077,
            0,
            "host.jsonl must deny group/other access (0600), got {active_mode:o}"
        );
        assert_eq!(
            active_mode, 0o600,
            "host.jsonl mode should be 0600, got {active_mode:o}"
        );

        let rotated = rotated_log_path(writer.path(), 1);
        assert!(rotated.exists(), "expected host.jsonl.1 to exist");
        let rotated_mode = fs::symlink_metadata(&rotated).unwrap().permissions().mode() & 0o777;
        assert_eq!(
            rotated_mode & 0o077,
            0,
            "host.jsonl.1 must deny group/other access (0600), got {rotated_mode:o}"
        );
        assert_eq!(
            rotated_mode, 0o600,
            "host.jsonl.1 mode should be 0600, got {rotated_mode:o}"
        );

        // Pre-existing permissive 0755 logs/ and 0644 host.jsonl must also be tightened on reopen.
        let legacy_dir = root.path().join("legacy-data-dir");
        let legacy_logs = legacy_dir.join("logs");
        let legacy_file = legacy_logs.join("host.jsonl");
        fs::create_dir_all(&legacy_logs).unwrap();
        fs::write(&legacy_file, "{\"legacy\":true}\n").unwrap();
        fs::set_permissions(&legacy_logs, fs::Permissions::from_mode(0o755)).unwrap();
        fs::set_permissions(&legacy_file, fs::Permissions::from_mode(0o644)).unwrap();

        let _reopened = HostLogWriter::open(&legacy_dir).unwrap();
        let tightened_dir = fs::symlink_metadata(&legacy_logs)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        let tightened_file = fs::symlink_metadata(&legacy_file)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            tightened_dir, 0o700,
            "existing logs/ must be tightened to 0700"
        );
        assert_eq!(
            tightened_file, 0o600,
            "existing host.jsonl must be tightened to 0600"
        );
    }

    #[test]
    fn host_log_rejects_symlink_at_active_and_rotated_paths() {
        let root = tempfile::tempdir().unwrap();
        let outside_target = root.path().join("outside.txt");
        fs::write(&outside_target, "untouched").unwrap();

        // 1. Symlink at host.jsonl must be refused on open.
        let data_dir = root.path().join("symlink-active");
        fs::create_dir_all(data_dir.join("logs")).unwrap();
        symlink(&outside_target, data_dir.join("logs/host.jsonl")).unwrap();

        let err = HostLogWriter::open(&data_dir)
            .err()
            .expect("opening symlinked host.jsonl must fail");
        assert!(
            matches!(
                err.kind(),
                io::ErrorKind::InvalidInput | io::ErrorKind::PermissionDenied
            ) || err.raw_os_error() == Some(libc::ELOOP),
            "unexpected error for symlinked host.jsonl: {err:?}"
        );
        assert_eq!(fs::read_to_string(&outside_target).unwrap(), "untouched");

        // 2. Symlink at host.jsonl.1 must fail closed during rotation.
        let rot_dir = root.path().join("symlink-rotated");
        let writer = HostLogWriter::open_with_rotation(&rot_dir, 300, 3, 16).unwrap();
        symlink(&outside_target, rotated_log_path(writer.path(), 1)).unwrap();

        for i in 0..8 {
            writer.record(
                HostLogLevel::Info,
                "rot-sym",
                format!("entry-{i:02}-enough-padding-to-force-rotation"),
                None,
            );
        }
        let stats = writer.stats();
        assert!(
            stats.dropped_on_error > 0,
            "rotation with symlinked archive slot must fail closed: {stats:?}"
        );
        assert_eq!(fs::read_to_string(&outside_target).unwrap(), "untouched");
        assert!(
            !rotated_log_path(writer.path(), 2).exists(),
            "symlinked .1 must not be shifted into .2"
        );

        // 3. Symlinked logs/ directory itself must be refused on open.
        let outside_dir = root.path().join("outside-dir");
        fs::create_dir_all(&outside_dir).unwrap();
        fs::set_permissions(&outside_dir, fs::Permissions::from_mode(0o755)).unwrap();
        let sym_dir_data = root.path().join("symlink-dir-data");
        fs::create_dir_all(&sym_dir_data).unwrap();
        symlink(&outside_dir, sym_dir_data.join("logs")).unwrap();

        assert!(
            HostLogWriter::open(&sym_dir_data).is_err(),
            "symlinked logs/ directory must be rejected"
        );
        let outside_mode = fs::symlink_metadata(&outside_dir)
            .unwrap()
            .permissions()
            .mode()
            & 0o777;
        assert_eq!(
            outside_mode, 0o755,
            "outside directory permissions must not be modified through symlink"
        );
    }
}
