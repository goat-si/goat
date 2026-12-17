//! Atomic writes and lock-free reads in Go's shape: a temporary file, its mode, fsync, then a rename over the target
//! (retried on Windows while another process holds the file open for up to 2 s), and JSON as `json.MarshalIndent`
//! with two spaces and a final LF.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`WriteAtomic`, `WriteJSON`, `ReadBytes`,
//! `ReadJSON`), `rename_unix.go`, `rename_windows.go`, `retry.go`.

use std::fs::{self, File};
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

use goat2_pen_proto::strictjson::{self, Value};

use crate::dirs::Home;
use crate::error::{Result, StoreError};

/// `os.CreateTemp(dir, prefix+"*")`: a new file with a random suffix, mode 0600.
pub(crate) fn create_temp(dir: &Path, prefix: &str) -> io::Result<(PathBuf, File)> {
    for _ in 0..10_000 {
        let mut n = [0u8; 4];
        getrandom::fill(&mut n).map_err(|e| io::Error::other(e.to_string()))?;
        let path = dir.join(format!("{prefix}{}", u32::from_le_bytes(n)));
        let mut o = fs::OpenOptions::new();
        o.write(true).create_new(true);
        #[cfg(unix)]
        std::os::unix::fs::OpenOptionsExt::mode(&mut o, 0o600);
        match o.open(&path) {
            Ok(f) => return Ok((path, f)),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "no unused temporary file name",
    ))
}

/// Whether an error is the moment a concurrent open or replace of the same file refuses on Windows
/// (`ERROR_ACCESS_DENIED`, `ERROR_SHARING_VIOLATION`); nothing is on Unix.
fn transient(e: &io::Error) -> bool {
    cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32))
}

/// `retryTransient`: retries `op` while it fails transiently, with growing waits until they would pass 2 s.
fn retry_transient<T>(
    mut op: impl FnMut() -> io::Result<T>,
    is_transient: impl Fn(&io::Error) -> bool,
) -> io::Result<T> {
    let budget = std::time::Duration::from_secs(2);
    let mut waited = std::time::Duration::ZERO;
    let mut next = std::time::Duration::from_millis(1);
    loop {
        match op() {
            Err(e) if is_transient(&e) && waited + next <= budget => {
                std::thread::sleep(next);
                waited += next;
                let mut r = [0u8; 8];
                let jitter = getrandom::fill(&mut r).map_or(0, |()| {
                    u64::from_le_bytes(r) % (next.as_nanos() as u64).max(1)
                });
                next += std::time::Duration::from_nanos(jitter);
            }
            other => return other,
        }
    }
}

/// `Replace`: renames `old` over `new`.
pub fn replace(old: &Path, new: &Path) -> io::Result<()> {
    retry_transient(|| fs::rename(old, new), transient)
}

/// `readFile`: reads without the state lock; on Windows retries a transient refusal (never a missing file).
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    retry_transient(
        || fs::read(path),
        |e| e.kind() != io::ErrorKind::NotFound && transient(e),
    )
}

#[cfg(unix)]
fn set_mode(f: &File, perm: u32) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    f.set_permissions(fs::Permissions::from_mode(perm))
}

#[cfg(not(unix))]
fn set_mode(f: &File, perm: u32) -> io::Result<()> {
    // Go's File.Chmod on Windows only sets or clears the read-only attribute from the owner write bit.
    let mut p = f.metadata()?.permissions();
    p.set_readonly(perm & 0o200 == 0);
    f.set_permissions(p)
}

impl Home {
    /// `WriteAtomic`: `data` to `name` through a temporary file and a rename.
    pub fn write_atomic(&self, name: &str, data: &[u8], perm: u32) -> Result<()> {
        let (tmp, mut f) = create_temp(self.dir(), &format!(".{name}.tmp"))?;
        let res = (|| {
            set_mode(&f, perm)?;
            f.write_all(data)?;
            f.sync_all()?;
            drop(f);
            replace(&tmp, &self.path(name))
        })();
        if res.is_err() {
            let _ = fs::remove_file(&tmp);
        }
        Ok(res?)
    }

    /// `WriteJSON`: `v` as `json.MarshalIndent(v, "", "  ")` plus LF, atomically.
    pub fn write_json(&self, name: &str, v: &Value, perm: u32) -> Result<()> {
        let mut b = strictjson::encode_indent(v);
        b.push(b'\n');
        self.write_atomic(name, &b, perm)
    }

    /// `ReadBytes`: `None` when the file does not exist.
    pub fn read_bytes(&self, name: &str) -> Result<Option<Vec<u8>>> {
        match read_file(&self.path(name)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// `ReadJSON`'s read and syntax check: the parsed value, `None` when the file does not exist. The caller's typed
    /// decode reports type errors with [`StoreError::json`].
    pub fn read_json(&self, name: &str) -> Result<Option<Value>> {
        let Some(b) = self.read_bytes(name)? else {
            return Ok(None);
        };
        strictjson::parse(&b)
            .map(Some)
            .map_err(|e| StoreError::json(name, e))
    }
}
