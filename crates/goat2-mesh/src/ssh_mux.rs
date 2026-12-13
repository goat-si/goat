//! Shared SSH ControlMaster socket lifecycle.
//!
//! One private directory holds a bounded set of control sockets. The registry never
//! starts a shell and never interpolates a target into a command string: [`master_args`]
//! is a fixed argv, and a target that is not a single token is refused.

use std::collections::BTreeMap;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use goat2_engine_api::private_fs;
use sha2::{Digest, Sha256};

/// How many live control sockets one registry keeps.
pub const MAX_MUX_SOCKETS: usize = 32;
/// macOS `sun_path` including the terminating NUL. Linux allows 108; the smaller bound is safe on both.
pub const CONTROL_PATH_SUN_BUDGET: usize = 104;
/// OpenSSH binds `ControlPath` plus `.` and 16 random bytes before it renames the socket.
pub const OPENSSH_TEMP_RESERVE: usize = 17;

/// A remote SSH endpoint. Every field is a single token, so it cannot change the argv that follows.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct MuxTarget {
    user: String,
    host: String,
    port: u16,
}

impl MuxTarget {
    pub fn parse(user: &str, host: &str, port: u16) -> Result<Self, MuxError> {
        if port == 0 || !is_token(user) || !is_token(host) || user.len() > 64 || host.len() > 253 {
            return Err(MuxError::InvalidTarget);
        }
        Ok(Self {
            user: user.to_owned(),
            host: host.to_owned(),
            port,
        })
    }

    pub fn user(&self) -> &str {
        &self.user
    }

    pub fn host(&self) -> &str {
        &self.host
    }

    pub fn port(&self) -> u16 {
        self.port
    }
}

fn is_token(value: &str) -> bool {
    let mut chars = value.chars();
    match chars.next() {
        Some(first) if first.is_ascii_alphanumeric() => {}
        _ => return false,
    }
    let ok = value
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-' | ':'));
    ok && !matches!(value.chars().last(), Some('.' | '-' | ':'))
}

/// Fixed OpenSSH argv for a master connection. `socket` is a path this registry created.
pub fn master_args(socket: &Path, target: &MuxTarget) -> Vec<String> {
    vec![
        "-o".to_owned(),
        "BatchMode=yes".to_owned(),
        "-o".to_owned(),
        "ControlMaster=auto".to_owned(),
        "-o".to_owned(),
        "ControlPersist=no".to_owned(),
        "-o".to_owned(),
        "ForwardAgent=no".to_owned(),
        "-o".to_owned(),
        "ForwardX11=no".to_owned(),
        "-o".to_owned(),
        "ClearAllForwardings=yes".to_owned(),
        "-o".to_owned(),
        "PermitLocalCommand=no".to_owned(),
        "-N".to_owned(),
        "-M".to_owned(),
        "-p".to_owned(),
        target.port.to_string(),
        "-S".to_owned(),
        socket.display().to_string(),
        "--".to_owned(),
        format!("{}@{}", target.user, target.host),
    ]
}

#[derive(Debug, thiserror::Error)]
pub enum MuxError {
    #[error("ssh mux directory is not private to this user")]
    Permission,
    #[error("ssh mux is holding {MAX_MUX_SOCKETS} sockets")]
    Full,
    #[error("ssh control path is too long for a unix socket")]
    PathTooLong,
    #[error("refusing a symlink in the ssh mux directory")]
    Symlink,
    #[error("ssh mux target is not a single token")]
    InvalidTarget,
    #[error("ssh mux operation was cancelled")]
    Cancelled,
    #[error("ssh mux path escaped its directory")]
    Escaped,
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[derive(Debug)]
struct Slot {
    socket: PathBuf,
}

/// The control sockets of one private directory.
#[derive(Debug)]
pub struct SshMux {
    root: PathBuf,
    slots: BTreeMap<MuxTarget, Slot>,
    cancelled: bool,
}

impl SshMux {
    /// Create `root` as a private directory (0700 / owner-only ACL) and refuse it when that did not hold.
    pub fn open(root: &Path) -> Result<Self, MuxError> {
        if is_symlink(root)? {
            return Err(MuxError::Symlink);
        }
        private_fs::create_private_dir_all(root)?;
        if !private_fs::is_private(root)? {
            return Err(MuxError::Permission);
        }
        Ok(Self {
            root: root.to_path_buf(),
            slots: BTreeMap::new(),
            cancelled: false,
        })
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn len(&self) -> usize {
        self.slots.len()
    }

    pub fn is_empty(&self) -> bool {
        self.slots.is_empty()
    }

    pub fn cancel(&mut self) -> Result<(), MuxError> {
        self.cancelled = true;
        self.cleanup()
    }

    /// Reserve a control socket. `alive` reports whether an existing socket still has a master.
    /// A dead socket inside this directory is removed and replaced. A symlink is left in place and refused.
    pub fn acquire(
        &mut self,
        target: &MuxTarget,
        alive: impl Fn(&Path) -> bool,
    ) -> Result<PathBuf, MuxError> {
        if self.cancelled {
            return Err(MuxError::Cancelled);
        }
        self.ensure_root()?;
        if let Some(slot) = self.slots.get(target) {
            if alive(&slot.socket) && socket_ok(&slot.socket)? {
                return Ok(slot.socket.clone());
            }
            let stale = slot.socket.clone();
            self.slots.remove(target);
            self.unlink_socket(&stale)?;
        }
        if self.slots.len() >= MAX_MUX_SOCKETS {
            return Err(MuxError::Full);
        }
        let socket = self.socket_path(target)?;
        if socket.exists() || is_symlink(&socket)? {
            self.unlink_socket(&socket)?;
        }
        self.slots.insert(
            target.clone(),
            Slot {
                socket: socket.clone(),
            },
        );
        Ok(socket)
    }

    pub fn release(&mut self, target: &MuxTarget) -> Result<(), MuxError> {
        if let Some(slot) = self.slots.remove(target) {
            self.unlink_socket(&slot.socket)?;
        }
        Ok(())
    }

    /// Remove every socket this registry created. Files it did not create stay.
    pub fn cleanup(&mut self) -> Result<(), MuxError> {
        let targets: Vec<_> = self.slots.keys().cloned().collect();
        for target in targets {
            self.release(&target)?;
        }
        Ok(())
    }

    fn ensure_root(&self) -> Result<(), MuxError> {
        if is_symlink(&self.root)? || !private_fs::is_private(&self.root)? {
            return Err(MuxError::Permission);
        }
        Ok(())
    }

    fn socket_path(&self, target: &MuxTarget) -> Result<PathBuf, MuxError> {
        let name = socket_name(target);
        let path = self.root.join(&name);
        if !control_path_fits(&path) {
            return Err(MuxError::PathTooLong);
        }
        self.contained(&path)?;
        Ok(path)
    }

    fn contained(&self, path: &Path) -> Result<(), MuxError> {
        if path.components().any(|c| matches!(c, Component::ParentDir)) {
            return Err(MuxError::Escaped);
        }
        let root = fs::canonicalize(&self.root)?;
        let parent = path.parent().ok_or(MuxError::Escaped)?;
        if fs::canonicalize(parent)? != root {
            return Err(MuxError::Escaped);
        }
        Ok(())
    }

    fn unlink_socket(&self, path: &Path) -> Result<(), MuxError> {
        if is_symlink(path)? {
            return Err(MuxError::Symlink);
        }
        if !path.exists() {
            return Ok(());
        }
        self.contained(path)?;
        if !socket_ok(path)? {
            return Err(MuxError::Permission);
        }
        fs::remove_file(path)?;
        Ok(())
    }
}

impl Drop for SshMux {
    fn drop(&mut self) {
        let _ = self.cleanup();
    }
}

pub fn control_path_fits(path: &Path) -> bool {
    path.as_os_str().len() + OPENSSH_TEMP_RESERVE < CONTROL_PATH_SUN_BUDGET
}

fn socket_name(target: &MuxTarget) -> String {
    let mut hasher = Sha256::new();
    hasher.update(target.user.as_bytes());
    hasher.update([0]);
    hasher.update(target.host.as_bytes());
    hasher.update(target.port.to_be_bytes());
    let digest = hasher.finalize();
    digest.iter().take(8).fold(String::new(), |mut out, byte| {
        out.push_str(&format!("{byte:02x}"));
        out
    })
}

fn is_symlink(path: &Path) -> Result<bool, MuxError> {
    match fs::symlink_metadata(path) {
        Ok(meta) => Ok(meta.file_type().is_symlink()),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(MuxError::Io(e)),
    }
}

fn socket_ok(path: &Path) -> Result<bool, MuxError> {
    if is_symlink(path)? {
        return Ok(false);
    }
    match private_fs::is_private(path) {
        Ok(private) => Ok(private),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(MuxError::Io(e)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goat2_engine_api::private_fs;

    fn target(host: &str) -> MuxTarget {
        MuxTarget::parse("goat", host, 22).unwrap()
    }

    #[test]
    fn rejects_targets_that_could_change_a_command() {
        for (user, host) in [
            ("goat;rm", "example.com"),
            ("goat", "example.com;rm"),
            ("goat", "example.com|id"),
            ("", "example.com"),
            ("goat", "host name"),
            ("-goat", "example.com"),
            ("goat", "example.com\n"),
        ] {
            assert!(MuxTarget::parse(user, host, 22).is_err(), "{user}@{host}");
        }
        assert!(MuxTarget::parse("goat", "example.com", 0).is_err());
    }

    #[test]
    fn master_args_are_a_fixed_argv() {
        let target = target("example.com");
        let args = master_args(Path::new("/tmp/mux.sock"), &target);
        let joined = args.join("\n");
        assert!(joined.contains("BatchMode=yes"));
        assert!(joined.contains("ControlMaster=auto"));
        assert!(joined.contains("PermitLocalCommand=no"));
        assert!(args.iter().any(|arg| arg == "--"));
        assert_eq!(args.last().map(String::as_str), Some("goat@example.com"));
        for arg in &args {
            assert!(
                arg.chars()
                    .all(|c| !matches!(c, '\n' | '\r' | ';' | '|' | '&' | '`' | '$'))
            );
        }
    }

    #[test]
    fn control_path_budget_refuses_a_long_directory() {
        let root = PathBuf::from(format!("/tmp/{}", "a".repeat(90)));
        let path = root.join("0123456789abcdef");
        assert!(!control_path_fits(&path));
    }

    #[test]
    fn acquire_is_bounded_reused_and_cleaned_without_touching_other_files() {
        let dir = tempfile::tempdir().unwrap();
        let mut mux = SshMux::open(dir.path()).unwrap();
        assert!(private_fs::is_private(dir.path()).unwrap());
        let note = dir.path().join("note.txt");
        private_fs::create_private_file(&note).unwrap();
        for index in 0..MAX_MUX_SOCKETS {
            let host = format!("h{index}.example");
            mux.acquire(&target(&host), |_| false).unwrap();
        }
        assert!(matches!(
            mux.acquire(&target("overflow.example"), |_| false),
            Err(MuxError::Full)
        ));
        let first = target("h0.example");
        let again = mux.acquire(&first, |_| true).unwrap();
        assert_eq!(mux.len(), MAX_MUX_SOCKETS);
        private_fs::create_private_file(&again).unwrap();
        let reused = mux.acquire(&first, |_| true).unwrap();
        assert_eq!(reused, again);
        mux.cleanup().unwrap();
        assert!(mux.is_empty());
        assert!(note.is_file());
        assert!(!again.exists());
    }

    #[test]
    fn a_dead_private_socket_is_replaced_and_a_wide_directory_fails_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut mux = SshMux::open(dir.path()).unwrap();
        let target = target("stale.example");
        let socket = mux.acquire(&target, |_| false).unwrap();
        private_fs::create_private_file(&socket).unwrap();
        let replaced = mux.acquire(&target, |_| false).unwrap();
        assert_eq!(replaced, socket);
        assert!(!socket.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            fs::set_permissions(dir.path(), fs::Permissions::from_mode(0o755)).unwrap();
            assert!(matches!(
                mux.acquire(&target, |_| false),
                Err(MuxError::Permission)
            ));
        }
    }

    #[test]
    fn cancel_drops_reserved_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let mut mux = SshMux::open(dir.path()).unwrap();
        let socket = mux.acquire(&target("cancel.example"), |_| false).unwrap();
        private_fs::create_private_file(&socket).unwrap();
        mux.cancel().unwrap();
        assert!(mux.is_empty());
        assert!(!socket.exists());
        assert!(matches!(
            mux.acquire(&target("later.example"), |_| false),
            Err(MuxError::Cancelled)
        ));
    }

    #[cfg(unix)]
    #[test]
    fn a_symlink_socket_is_not_removed() {
        let dir = tempfile::tempdir().unwrap();
        let mut mux = SshMux::open(dir.path()).unwrap();
        let target = target("link.example");
        let socket = mux.acquire(&target, |_| false).unwrap();
        std::os::unix::fs::symlink("/etc/passwd", &socket).unwrap();
        assert!(matches!(
            mux.acquire(&target, |_| false),
            Err(MuxError::Symlink)
        ));
        assert!(socket.symlink_metadata().unwrap().file_type().is_symlink());
    }
}
