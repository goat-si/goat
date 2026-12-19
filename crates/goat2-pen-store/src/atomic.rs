//! Atomic writes and lock-free reads in Go's shape: a temporary file, its mode, fsync, then a rename over the target
//! (retried on Windows while another process holds the file open for up to 2 s), and JSON as `json.MarshalIndent`
//! with two spaces and a final LF.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`WriteAtomic`, `WriteJSON`, `ReadBytes`,
//! `ReadJSON`), `rename_unix.go`, `rename_windows.go`, `retry.go`.

use std::fs::{self, File};
use std::io::{self, Read as _, Write as _};
use std::path::{Path, PathBuf};

use goat2_pen_proto::strictjson::{self, Value};
use zeroize::Zeroizing;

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
///
/// Reads internally through [`read_file_zeroizing`] so partial buffers on I/O errors are wiped before freeing.
pub fn read_file(path: &Path) -> io::Result<Vec<u8>> {
    read_file_zeroizing(path).map(|mut b| std::mem::take(&mut *b))
}

/// Like [`read_file`], reading directly into [`Zeroizing`] storage from the first byte so partial reads on I/O error
/// and buffer growth never leave unzeroized copies of secret-bearing files on the heap.
pub(crate) fn read_file_zeroizing(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    retry_transient(
        || read_file_zeroizing_once(path),
        |e| e.kind() != io::ErrorKind::NotFound && transient(e),
    )
}

fn read_file_zeroizing_once(path: &Path) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut f = File::open(path)?;
    // Cap initial hint to avoid huge allocations on special files; ordinary state files are small.
    let hint = f
        .metadata()
        .ok()
        .and_then(|m| usize::try_from(m.len()).ok())
        .map_or(0, |n| n.min(16 * 1024 * 1024));
    let mut out = Zeroizing::new(Vec::with_capacity(hint));
    let mut chunk = Zeroizing::new([0u8; 8192]);
    loop {
        match f.read(chunk.as_mut_slice()) {
            Ok(0) => return Ok(out),
            Ok(n) => {
                if out.len().saturating_add(n) > out.capacity() {
                    // Grow into a fresh Zeroizing buffer so the previous allocation is wiped before freeing.
                    let needed = out.len().saturating_add(n);
                    let next_cap = out.capacity().saturating_mul(2).max(needed);
                    let mut grown = Zeroizing::new(Vec::with_capacity(next_cap));
                    grown.extend_from_slice(&out);
                    out = grown;
                }
                out.extend_from_slice(&chunk[..n]);
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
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
    ///
    /// Serializes into a pre-sized [`Zeroizing`] buffer (including the trailing LF, without intermediate
    /// reallocations) and wipes it before returning, including on I/O errors.
    pub fn write_json(&self, name: &str, v: &Value, perm: u32) -> Result<()> {
        let b = strictjson::encode_indent_zeroizing_line(v);
        self.write_atomic(name, &b, perm)
    }

    /// `ReadBytes`: `None` when the file does not exist. Partial buffers on I/O errors are wiped before freeing.
    pub fn read_bytes(&self, name: &str) -> Result<Option<Vec<u8>>> {
        Ok(self
            .read_bytes_zeroizing(name)?
            .map(|mut b| std::mem::take(&mut *b)))
    }

    /// Like [`Home::read_bytes`], returning [`Zeroizing`] storage directly for credential files.
    pub fn read_bytes_zeroizing(&self, name: &str) -> Result<Option<Zeroizing<Vec<u8>>>> {
        match read_file_zeroizing(&self.path(name)) {
            Ok(b) => Ok(Some(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e.into()),
        }
    }

    /// `ReadJSON`'s read and syntax check: the parsed value, `None` when the file does not exist. The caller's typed
    /// decode reports type errors with [`StoreError::json`].
    ///
    /// Raw file bytes are read into [`Zeroizing`] storage from the first byte and wiped after parsing (and on error);
    /// the returned `strictjson::Value` wipes its strings, numbers and object keys on drop.
    pub fn read_json(&self, name: &str) -> Result<Option<Value>> {
        let b = match read_file_zeroizing(&self.path(name)) {
            Ok(b) => b,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.into()),
        };
        strictjson::parse(&b)
            .map(Some)
            .map_err(|e| StoreError::json(name, e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use zeroize::ZeroizeOnDrop;

    fn assert_zeroize_on_drop<T: ZeroizeOnDrop>() {}

    #[test]
    fn value_is_zeroize_on_drop_and_encode_indent_line_has_zero_reallocations() {
        assert_zeroize_on_drop::<Value>();
        let v = Value::Object(vec![
            ("signSeed".into(), Value::String("secret-seed-value".into())),
            (
                "nested".into(),
                Value::Array(vec![
                    Value::Number("123456".into()),
                    Value::Object(vec![(
                        "k".into(),
                        Value::String("line\n<tag>&\"quote\"\u{2028}".into()),
                    )]),
                ]),
            ),
        ]);
        let mut expected = strictjson::encode_indent(&v);
        expected.push(b'\n');
        let got = strictjson::encode_indent_zeroizing_line(&v);
        assert_eq!(got.as_slice(), expected.as_slice());
        assert_eq!(
            got.capacity(),
            got.len(),
            "encode_indent_zeroizing_line must pre-size without reallocating"
        );
    }

    #[test]
    fn read_file_zeroizing_reads_small_and_multi_chunk_files() {
        let dir = tempfile::tempdir().expect("tempdir");
        let p = dir.path().join("big.json");
        let payload = vec![b'A'; 20_000];
        fs::write(&p, &payload).expect("write");
        let got = read_file_zeroizing(&p).expect("read");
        assert_eq!(got.as_slice(), payload.as_slice());
    }
}
