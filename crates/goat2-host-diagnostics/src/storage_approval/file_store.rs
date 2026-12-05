//! Private, descriptor-anchored transactions for the storage approval ledger.
use serde::{de::DeserializeOwned, Serialize};
use std::{io, path::Path};

pub type Error = io::Error;

/// Mutate a ledger under an exclusive cross-process lock. A failed closure never writes it.
pub fn transact<T, F, R>(data_dir: &Path, f: F) -> Result<R, Error>
where
    T: Default + DeserializeOwned + Serialize,
    F: FnOnce(&mut T) -> Result<R, Error>,
{
    platform::transact(data_dir, f)
}

#[cfg(not(unix))]
mod platform {
    use super::*;
    pub fn transact<T, F, R>(_: &Path, _: F) -> io::Result<R>
    where
        T: Default + DeserializeOwned + Serialize,
        F: FnOnce(&mut T) -> io::Result<R>,
    {
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "storage approval transactions unsupported on this platform",
        ))
    }
}

#[cfg(unix)]
mod platform {
    use super::*;
    use std::{
        ffi::{CString, OsStr},
        fs::File,
        io::{Read, Write},
        os::{
            fd::{AsRawFd, FromRawFd, RawFd},
            unix::{ffi::OsStrExt, fs::MetadataExt},
        },
        path::Component,
        sync::atomic::{AtomicU64, Ordering},
        thread,
        time::{Duration, Instant},
    };

    const MAX_BYTES: u64 = 1024 * 1024;
    static NEXT_TEMP: AtomicU64 = AtomicU64::new(0);
    const DIR_FLAGS: i32 = libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC;
    const FILE_FLAGS: i32 = libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK;

    fn invalid(message: &str) -> io::Error {
        io::Error::new(io::ErrorKind::InvalidData, message)
    }
    fn name(s: &OsStr) -> io::Result<CString> {
        CString::new(s.as_bytes()).map_err(|_| invalid("NUL in path"))
    }
    fn open_at(dir: RawFd, path: &OsStr, flags: i32, mode: libc::c_uint) -> io::Result<File> {
        let name = name(path)?;
        // SAFETY: name is NUL terminated; successful openat returns a new owned descriptor.
        // C variadic arguments undergo integer promotion, including Darwin's u16 mode_t.
        let fd = unsafe { libc::openat(dir, name.as_ptr(), flags, mode) };
        if fd < 0 {
            Err(io::Error::last_os_error())
        } else {
            Ok(unsafe { File::from_raw_fd(fd) })
        }
    }
    fn validate(file: &File, directory: bool, private: bool) -> io::Result<()> {
        let m = file.metadata()?;
        // SAFETY: geteuid has no preconditions.
        if m.uid() != unsafe { libc::geteuid() }
            || (directory && !m.is_dir())
            || (!directory && (!m.is_file() || m.nlink() != 1))
            || m.mode() & if private { 0o077 } else { 0o022 } != 0
        {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("insecure storage approval path: directory={directory}, private={private}, mode={:o}, owner_matches={}, links={}", m.mode() & 0o777, m.uid() == unsafe { libc::geteuid() }, m.nlink()),
            ));
        }
        Ok(())
    }
    fn root(path: &Path) -> io::Result<File> {
        let initial = if path.is_absolute() { "/" } else { "." };
        let initial = CString::new(initial).unwrap();
        // SAFETY: initial is NUL terminated and the descriptor is owned on success.
        let fd = unsafe { libc::open(initial.as_ptr(), DIR_FLAGS) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let mut dir = unsafe { File::from_raw_fd(fd) };
        for component in path.components() {
            match component {
                Component::RootDir | Component::CurDir => (),
                Component::Normal(part) => dir = open_at(dir.as_raw_fd(), part, DIR_FLAGS, 0)?,
                _ => return Err(invalid("parent or prefix in data directory")),
            }
        }
        validate(&dir, true, false)?;
        Ok(dir)
    }
    fn runtime(root: &File) -> io::Result<File> {
        let n = OsStr::new("runtime");
        let c = name(n)?;
        // SAFETY: descriptor and pathname remain valid throughout the call.
        if unsafe { libc::mkdirat(root.as_raw_fd(), c.as_ptr(), 0o700) } < 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        } else {
            root.sync_all()?;
        }
        let dir = open_at(root.as_raw_fd(), n, DIR_FLAGS, 0)?;
        validate(&dir, true, true)?;
        Ok(dir)
    }
    fn lock(dir: &File) -> io::Result<File> {
        let file = open_at(
            dir.as_raw_fd(),
            OsStr::new("storage-approvals.lock"),
            libc::O_RDWR | libc::O_CREAT | FILE_FLAGS,
            0o600,
        )?;
        validate(&file, false, true)?;
        let deadline = Instant::now() + Duration::from_secs(5);
        loop {
            // SAFETY: flock operates on the open lock descriptor; closing it releases the lock.
            if unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) } == 0 {
                return Ok(file);
            }
            let e = io::Error::last_os_error();
            if e.kind() == io::ErrorKind::Interrupted {
                continue;
            }
            if e.kind() != io::ErrorKind::WouldBlock {
                return Err(e);
            }
            if Instant::now() >= deadline {
                return Err(io::Error::new(
                    io::ErrorKind::TimedOut,
                    "storage approval lock timeout",
                ));
            }
            thread::sleep(Duration::from_millis(10));
        }
    }
    struct Temp<'a> {
        dir: &'a File,
        name: CString,
        armed: bool,
    }
    impl Drop for Temp<'_> {
        fn drop(&mut self) {
            if self.armed {
                // SAFETY: this pathname was created exclusively by this transaction.
                unsafe {
                    libc::unlinkat(self.dir.as_raw_fd(), self.name.as_ptr(), 0);
                }
            }
        }
    }
    fn save(dir: &File, bytes: &[u8]) -> io::Result<()> {
        let mut created = None;
        for _ in 0..128 {
            let candidate = format!(
                ".storage-approvals.{}.{}.tmp",
                std::process::id(),
                NEXT_TEMP.fetch_add(1, Ordering::Relaxed)
            );
            match open_at(
                dir.as_raw_fd(),
                OsStr::new(&candidate),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | FILE_FLAGS,
                0o600,
            ) {
                Ok(file) => {
                    created = Some((
                        file,
                        Temp {
                            dir,
                            name: CString::new(candidate).unwrap(),
                            armed: true,
                        },
                    ));
                    break;
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(e),
            }
        }
        let (mut file, mut temp) = created.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::AlreadyExists,
                "cannot allocate storage approval temporary file",
            )
        })?;
        file.write_all(bytes)?;
        file.sync_all()?;
        let dest = CString::new("storage-approvals.json").unwrap();
        // SAFETY: both names are valid and are relative to the held directory descriptor.
        if unsafe {
            libc::renameat(
                dir.as_raw_fd(),
                temp.name.as_ptr(),
                dir.as_raw_fd(),
                dest.as_ptr(),
            )
        } < 0
        {
            return Err(io::Error::last_os_error());
        }
        temp.armed = false;
        dir.sync_all()
    }
    pub fn transact<T, F, R>(data_dir: &Path, f: F) -> io::Result<R>
    where
        T: Default + DeserializeOwned + Serialize,
        F: FnOnce(&mut T) -> io::Result<R>,
    {
        let root = root(data_dir)?;
        let dir = runtime(&root)?;
        let _lock = lock(&dir)?;
        let mut value: T = match open_at(
            dir.as_raw_fd(),
            OsStr::new("storage-approvals.json"),
            libc::O_RDONLY | FILE_FLAGS,
            0,
        ) {
            Ok(file) => {
                validate(&file, false, true)?;
                if file.metadata()?.len() > MAX_BYTES {
                    return Err(invalid("storage approval ledger too large"));
                }
                let mut bytes = Vec::new();
                file.take(MAX_BYTES + 1).read_to_end(&mut bytes)?;
                if bytes.len() as u64 > MAX_BYTES {
                    return Err(invalid("storage approval ledger too large"));
                }
                serde_json::from_slice(&bytes)
                    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => T::default(),
            Err(e) => return Err(e),
        };
        let result = f(&mut value)?;
        let bytes = serde_json::to_vec(&value)
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(invalid("storage approval ledger too large"));
        }
        save(&dir, &bytes)?;
        Ok(result)
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use std::{
        fs,
        os::unix::fs::{symlink, MetadataExt, PermissionsExt},
        sync::Arc,
    };

    fn scratch() -> tempfile::TempDir {
        // On macOS the default temporary path can traverse /var -> /private/var.
        let root = fs::canonicalize(std::env::temp_dir()).unwrap();
        let dir = tempfile::Builder::new().tempdir_in(root).unwrap();
        fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o700)).unwrap();
        dir
    }

    #[test]
    fn file_store_reopen_mode_and_failed_mutation() {
        let dir = scratch();
        transact::<u64, _, _>(dir.path(), |n| {
            *n = 7;
            Ok(())
        })
        .unwrap();
        let path = dir.path().join("runtime/storage-approvals.json");
        assert_eq!(fs::metadata(&path).unwrap().mode() & 0o777, 0o600);
        assert!(transact::<u64, _, ()>(dir.path(), |n| {
            *n = 9;
            Err(io::Error::new(io::ErrorKind::PermissionDenied, "denied"))
        })
        .is_err());
        assert_eq!(transact::<u64, _, _>(dir.path(), |n| Ok(*n)).unwrap(), 7);
    }
    #[test]
    fn file_store_rejects_symlinks_corruption_and_insecure_files() {
        let dir = scratch();
        fs::create_dir(dir.path().join("runtime")).unwrap();
        fs::set_permissions(
            dir.path().join("runtime"),
            fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let ledger = dir.path().join("runtime/storage-approvals.json");
        let other = dir.path().join("other");
        fs::write(&other, "4").unwrap();
        symlink(&other, &ledger).unwrap();
        assert!(transact::<u64, _, _>(dir.path(), |_| Ok(())).is_err());
        fs::remove_file(&ledger).unwrap();
        fs::write(&ledger, "not json").unwrap();
        fs::set_permissions(&ledger, fs::Permissions::from_mode(0o600)).unwrap();
        assert_eq!(
            transact::<u64, _, _>(dir.path(), |_| Ok(()))
                .unwrap_err()
                .kind(),
            io::ErrorKind::InvalidData
        );
        fs::write(&ledger, "4").unwrap();
        fs::set_permissions(&ledger, fs::Permissions::from_mode(0o644)).unwrap();
        assert!(transact::<u64, _, _>(dir.path(), |_| Ok(())).is_err());
    }
    #[test]
    fn file_store_concurrent_instances_preserve_updates() {
        let dir = Arc::new(scratch());
        let threads: Vec<_> = (0..2)
            .map(|_| {
                let dir = Arc::clone(&dir);
                std::thread::spawn(move || {
                    for _ in 0..30 {
                        transact::<u64, _, _>(dir.path(), |n| {
                            *n += 1;
                            Ok(())
                        })
                        .unwrap();
                    }
                })
            })
            .collect();
        for thread in threads {
            thread.join().unwrap();
        }
        assert_eq!(transact::<u64, _, _>(dir.path(), |n| Ok(*n)).unwrap(), 60);
    }

    #[test]
    fn file_store_process_worker() {
        let Some(path) = std::env::var_os("GOAT_STORE_TEST_DIR") else {
            return;
        };
        for _ in 0..20 {
            transact::<u64, _, _>(Path::new(&path), |n| {
                *n += 1;
                Ok(())
            })
            .unwrap();
        }
    }

    #[test]
    fn file_store_cross_process_updates() {
        let dir = scratch();
        let exe = std::env::current_exe().unwrap();
        let mut children: Vec<_> = (0..2)
            .map(|_| {
                std::process::Command::new(&exe)
                    .env_clear()
                    .env("GOAT_STORE_TEST_DIR", dir.path())
                    .arg("file_store_process_worker")
                    .spawn()
                    .unwrap()
            })
            .collect();
        for child in &mut children {
            assert!(child.wait().unwrap().success());
        }
        assert_eq!(transact::<u64, _, _>(dir.path(), |n| Ok(*n)).unwrap(), 40);
    }
}
