//! Nonblocking microphone lock across tasks and processes (flock on Unix, LockFileEx on Windows).
//! Never unlink the file. A replacement inode would allow simultaneous owners.

use std::collections::HashMap;
use std::fmt;
use std::fs::{File, OpenOptions, TryLockError};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};

use serde::{Deserialize, Serialize};

/// Relative lock file path under a speech service's `data_dir`.
pub const AUDIO_CAPTURE_LOCK_RELATIVE_PATH: &str = "speech/audio-capture.lock";
/// Upper bound on owner metadata bytes read from a contended lock file.
const MAX_OWNER_METADATA_BYTES: u64 = 1024;

/// Normalized paths catch contention within the process before the OS lock.
static IN_PROCESS_LOCKS: LazyLock<Mutex<HashMap<PathBuf, AudioLockOwner>>> =
    LazyLock::new(|| Mutex::new(HashMap::new()));

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AudioCaptureKind {
    Dictation,
    LiveVoice,
}

impl fmt::Display for AudioCaptureKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Dictation => f.write_str("dictation"),
            Self::LiveVoice => f.write_str("live_voice"),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AudioLockOwner {
    pub session_id: String,
    pub kind: AudioCaptureKind,
    pub pid: u32,
}

impl AudioLockOwner {
    /// Creates an owner record tagged with the current process id.
    #[must_use]
    pub fn current_process(session_id: impl Into<String>, kind: AudioCaptureKind) -> Self {
        Self {
            session_id: session_id.into(),
            kind,
            pid: std::process::id(),
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum AudioLockError {
    #[error("{}", format_busy_message(.holder.as_ref()))]
    Busy {
        path: PathBuf,
        holder: Option<AudioLockOwner>,
    },
    #[error("invalid audio capture lock path {}: {reason}", path.display())]
    InvalidPath { path: PathBuf, reason: &'static str },
    #[error("failed to open or lock audio capture file {}: {source}", path.display())]
    Io {
        path: PathBuf,
        source: std::io::Error,
    },
}

fn format_busy_message(holder: Option<&AudioLockOwner>) -> String {
    match holder {
        Some(owner) => format!(
            "audio capture is busy (held by {} session '{}', pid {})",
            owner.kind, owner.session_id, owner.pid
        ),
        None => "audio capture is already in use by another session".to_owned(),
    }
}

#[must_use]
pub fn default_lock_path(data_dir: &Path) -> PathBuf {
    data_dir.join(AUDIO_CAPTURE_LOCK_RELATIVE_PATH)
}

/// Dropping the handle or exiting releases the lock without deleting the file.
#[derive(Debug)]
pub struct AudioCaptureLock {
    file: Option<File>,
    canonical_key: PathBuf,
    path: PathBuf,
    owner: AudioLockOwner,
}

impl AudioCaptureLock {
    pub fn try_acquire_in_data_dir(
        data_dir: &Path,
        owner: AudioLockOwner,
    ) -> Result<Self, AudioLockError> {
        Self::try_acquire(&default_lock_path(data_dir), owner)
    }

    /// Returns [`AudioLockError::Busy`] immediately on local or cross-process contention.
    pub fn try_acquire(path: &Path, owner: AudioLockOwner) -> Result<Self, AudioLockError> {
        let canonical_key = prepare_and_normalize_lock_path(path)?;

        {
            let mut active = IN_PROCESS_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
            if let Some(existing) = active.get(&canonical_key) {
                return Err(AudioLockError::Busy {
                    path: path.to_path_buf(),
                    holder: Some(existing.clone()),
                });
            }
            active.insert(canonical_key.clone(), owner.clone());
        }

        let mut rollback = InProcessRollback {
            key: Some(canonical_key.clone()),
        };

        let mut file = open_lock_file(&canonical_key, path)?;
        match file.try_lock() {
            Ok(()) => {
                write_owner_metadata(&mut file, &owner);
                rollback.disarm();
                Ok(Self {
                    file: Some(file),
                    canonical_key,
                    path: path.to_path_buf(),
                    owner,
                })
            }
            Err(TryLockError::WouldBlock) => {
                let holder = read_owner_metadata(&canonical_key);
                drop(rollback);
                Err(AudioLockError::Busy {
                    path: path.to_path_buf(),
                    holder,
                })
            }
            Err(TryLockError::Error(source)) => {
                drop(rollback);
                Err(AudioLockError::Io {
                    path: path.to_path_buf(),
                    source,
                })
            }
        }
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }

    #[must_use]
    pub fn owner(&self) -> &AudioLockOwner {
        &self.owner
    }
}

impl Drop for AudioCaptureLock {
    fn drop(&mut self) {
        // Unlock the file first so a local successor can acquire it immediately.
        if let Some(file) = self.file.take() {
            let _ = file.unlock();
            drop(file);
        }
        let mut active = IN_PROCESS_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
        active.remove(&self.canonical_key);
    }
}

struct InProcessRollback {
    key: Option<PathBuf>,
}

impl InProcessRollback {
    fn disarm(&mut self) {
        self.key = None;
    }
}

impl Drop for InProcessRollback {
    fn drop(&mut self) {
        if let Some(key) = self.key.take() {
            let mut active = IN_PROCESS_LOCKS.lock().unwrap_or_else(|p| p.into_inner());
            active.remove(&key);
        }
    }
}

fn prepare_and_normalize_lock_path(path: &Path) -> Result<PathBuf, AudioLockError> {
    let Some(file_name) = path.file_name() else {
        return Err(AudioLockError::InvalidPath {
            path: path.to_path_buf(),
            reason: "lock path must include a file name",
        });
    };
    let parent = match path.parent() {
        Some(p) if !p.as_os_str().is_empty() => p,
        _ => Path::new("."),
    };
    std::fs::create_dir_all(parent).map_err(|source| AudioLockError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let canonical_parent = std::fs::canonicalize(parent).map_err(|source| AudioLockError::Io {
        path: path.to_path_buf(),
        source,
    })?;
    let normalized = canonical_parent.join(file_name);
    if let Ok(meta) = std::fs::symlink_metadata(&normalized)
        && meta.file_type().is_symlink()
    {
        return Err(AudioLockError::InvalidPath {
            path: path.to_path_buf(),
            reason: "lock file must not be a symbolic link",
        });
    }
    Ok(normalized)
}

fn open_lock_file(normalized: &Path, original: &Path) -> Result<File, AudioLockError> {
    let mut options = OpenOptions::new();
    options.read(true).write(true).create(true).truncate(false);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.mode(0o600);
        options.custom_flags(libc::O_NOFOLLOW);
    }
    options.open(normalized).map_err(|source| {
        #[cfg(unix)]
        if source.raw_os_error() == Some(libc::ELOOP) {
            return AudioLockError::InvalidPath {
                path: original.to_path_buf(),
                reason: "lock file must not be a symbolic link",
            };
        }
        AudioLockError::Io {
            path: original.to_path_buf(),
            source,
        }
    })
}

fn write_owner_metadata(file: &mut File, owner: &AudioLockOwner) {
    let Ok(mut payload) = serde_json::to_vec(owner) else {
        return;
    };
    payload.push(b'\n');
    let _ = file.set_len(0);
    let _ = file.seek(SeekFrom::Start(0));
    let _ = file.write_all(&payload);
    let _ = file.flush();
}

fn read_owner_metadata(normalized: &Path) -> Option<AudioLockOwner> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW);
    }
    let file = options.open(normalized).ok()?;
    let mut buf = Vec::new();
    // On Windows mandatory LockFileEx prevents reading a locked region; returning None is expected.
    file.take(MAX_OWNER_METADATA_BYTES)
        .read_to_end(&mut buf)
        .ok()?;
    serde_json::from_slice(&buf).ok()
}

#[cfg(test)]
#[path = "audio_lock_tests.rs"]
mod tests;
