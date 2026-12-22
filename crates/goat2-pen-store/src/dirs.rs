//! The data home: `<home>/pen` layout, private 0700 (a protected user DACL on Windows), the channel marker by hard
//! link, the `left` and `down` markers, and refusal of the other channel's default home before anything is written.
//!
//! Owner: lane P1-B (store + mesh). Ports: `pen/internal/state/state.go` (`Dir`, `OpenDir`, `claimChannel`,
//! `claimOnce`, `samePath`), `names.go`, `private_unix.go`, `private_windows.go`.

use std::ffi::OsString;
use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

pub use goat2_pen_proto::wire::ChannelTag;

use crate::atomic;
use crate::error::{Result, StoreError};
use crate::lock::{self, LockGuard};

/// The channel marker's file name.
pub const CHANNEL_FILE: &str = "channel";
/// Written by `goat2-pen leave`; a service restart then refuses to start (`daemon.LeftMarker`).
pub const LEFT_MARKER: &str = "left";
/// Written when the daemon receives op `stop` (`daemon.DownMarker`).
pub const DOWN_MARKER: &str = "down";
/// The writer lock every state change takes.
pub const STATE_LOCK: &str = "state.lock";
/// The running daemon's lock.
pub const DAEMON_LOCK: &str = "daemon.lock";

/// `product`: `goat2` or `goat2-dev`.
pub fn product(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "goat2",
        ChannelTag::Dev => "goat2-dev",
    }
}

/// `Binary`: the Go executable name the texts use, `goat2-pen` or `goat2-dev-pen`.
pub fn binary(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "goat2-pen",
        ChannelTag::Dev => "goat2-dev-pen",
    }
}

/// `Env(name)`: `GOAT2_PEN_<name>`, or `GOAT2_DEV_PEN_<name>` in a Dev build.
pub fn env_name(ch: ChannelTag, name: &str) -> String {
    match ch {
        ChannelTag::Release => format!("GOAT2_PEN_{name}"),
        ChannelTag::Dev => format!("GOAT2_DEV_PEN_{name}"),
    }
}

/// `channelName`: what a home's channel marker holds.
pub fn channel_name(ch: ChannelTag) -> &'static str {
    match ch {
        ChannelTag::Release => "release",
        ChannelTag::Dev => "dev",
    }
}

/// `os.UserHomeDir`: `$HOME` on Unix, `%USERPROFILE%` on Windows; `None` when unset or empty.
pub fn user_home() -> Option<PathBuf> {
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    std::env::var_os(var)
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
}

/// `filepath.Abs`: absolute against the working directory, then cleaned lexically (`filepath.Clean`).
pub fn absolute(p: &Path) -> io::Result<PathBuf> {
    let joined = if p.is_absolute() {
        p.to_path_buf()
    } else {
        std::env::current_dir()?.join(p)
    };
    Ok(clean(&joined))
}

fn clean(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push(c);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The default home under `home`: `<home>/.goat2/pen` or `<home>/.goat2-dev/pen`.
pub fn default_dir_in(ch: ChannelTag, home: &Path) -> PathBuf {
    home.join(format!(".{}", product(ch))).join("pen")
}

/// `state.Dir`: `$GOAT2_PEN_HOME` (made absolute) or the default home.
pub fn dir(ch: ChannelTag) -> io::Result<PathBuf> {
    if let Some(d) = std::env::var_os(env_name(ch, "HOME")).filter(|d| !d.is_empty()) {
        return absolute(Path::new(&d));
    }
    let home = user_home()
        .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "$HOME is not defined"))?;
    Ok(default_dir_in(ch, &home))
}

/// `resolved`: symlinks resolved through the longest part of `p` that exists.
fn resolved(p: &Path) -> PathBuf {
    let Ok(abs) = absolute(p) else {
        return clean(p);
    };
    let mut rest: Vec<OsString> = Vec::new();
    let mut cur = abs.clone();
    loop {
        if let Ok(r) = fs::canonicalize(&cur) {
            let mut out = r;
            for part in rest.iter().rev() {
                out.push(part);
            }
            return out;
        }
        let Some(name) = cur.file_name().map(OsString::from) else {
            return abs;
        };
        rest.push(name);
        if !cur.pop() {
            return abs;
        }
    }
}

/// `samePath`: two folders as the file system sees them (symlinks resolved, case ignored on macOS and Windows).
pub fn same_path(a: &Path, b: &Path) -> bool {
    if a.as_os_str().is_empty() || b.as_os_str().is_empty() {
        return false;
    }
    let (ca, cb) = (resolved(a), resolved(b));
    if cfg!(any(target_os = "macos", windows)) {
        ca.to_string_lossy().to_lowercase() == cb.to_string_lossy().to_lowercase()
    } else {
        ca == cb
    }
}

/// `isOtherChannelsDefault`: `~/.goat2-dev/pen` for a release build, `~/.goat2/pen` for a Dev build.
pub fn is_other_channels_default(ch: ChannelTag, d: &Path, home: Option<&Path>) -> bool {
    let other = match ch {
        ChannelTag::Release => ChannelTag::Dev,
        ChannelTag::Dev => ChannelTag::Release,
    };
    home.is_some_and(|h| same_path(d, &default_dir_in(other, h)))
}

/// `SSHFilesFor`: whether the node at `d` keeps its ssh files in the user's `~/.ssh`: this channel's default node,
/// however its folder is spelled or reached, or a node inside a scratch home (the user's home itself in a temporary
/// folder). Any other node keeps them in `<d>/ssh` ([own_ssh_dir]): a test's node on a temporary `GOAT2_PEN_HOME`
/// once replaced the owner's files there and broke live SSH (P0 2026-12-22,
/// docs/design/devlog/2026-12-22-pen-ssh-config-isolation.md).
pub fn uses_user_ssh_dir(ch: ChannelTag, d: &Path, home: Option<&Path>) -> bool {
    home.is_some_and(|h| {
        same_path(d, &default_dir_in(ch, h)) || (is_temporary(h) && inside(d, h, FOLDS_CASE))
    })
}

/// Where a node that is not the user's own keeps its ssh config and `known_hosts`.
pub fn own_ssh_dir(d: &Path) -> PathBuf {
    d.join("ssh")
}

/// `IsTemporary`: inside a folder for temporary files, this process's or, on unix, one of the usual ones (whatever made
/// `d` can have had another TMPDIR).
pub fn is_temporary(d: &Path) -> bool {
    let mut roots = vec![std::env::temp_dir()];
    if cfg!(not(windows)) {
        roots.extend(["/tmp", "/var/tmp", "/var/folders"].map(PathBuf::from));
    }
    // A TMPDIR of / says nothing about d.
    roots
        .iter()
        .any(|r| resolved(r).parent().is_some() && inside(d, r, FOLDS_CASE))
}

/// The default file systems ignore case there.
const FOLDS_CASE: bool = cfg!(any(target_os = "macos", windows));

/// Whether `p` is strictly inside `root`, symlinks resolved on both sides.
fn inside(p: &Path, root: &Path, fold: bool) -> bool {
    let form = |p: &Path| {
        let r = resolved(p);
        if fold {
            PathBuf::from(r.to_string_lossy().to_lowercase())
        } else {
            r
        }
    };
    let (p, root) = (form(p), form(root));
    p != root && p.starts_with(&root)
}

/// One opened data home (Go's `state.Store`).
#[derive(Debug, Clone)]
pub struct Home {
    dir: PathBuf,
    channel: ChannelTag,
}

impl Home {
    /// `state.Open`: opens (and creates, private to this user) this channel's home.
    pub fn open(ch: ChannelTag) -> Result<Home> {
        Home::open_dir(ch, &dir(ch)?)
    }

    /// `OpenDir` with the user's home folder from the environment.
    pub fn open_dir(ch: ChannelTag, d: &Path) -> Result<Home> {
        Home::open_dir_with(ch, d, user_home().as_deref())
    }

    /// `OpenDir`: refuses the other channel's default folder before anything is created there, creates `d` 0700,
    /// makes it private (repair, not refusal; a folder that cannot be restricted is an error), then claims the
    /// channel. `home` is the user's home folder the default folders are under.
    pub fn open_dir_with(ch: ChannelTag, d: &Path, home: Option<&Path>) -> Result<Home> {
        if is_other_channels_default(ch, d, home) {
            return Err(StoreError::Refused(format!(
                "{} is the other Pen 2 channel's default folder; this {} never uses it",
                d.display(),
                binary(ch)
            )));
        }
        create_private_dir_all(d)?;
        restrict_dir(d)?;
        let h = Home {
            dir: d.to_path_buf(),
            channel: ch,
        };
        h.claim_channel(home)?;
        Ok(h)
    }

    /// The folder.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// The channel this home was opened for.
    pub fn channel(&self) -> ChannelTag {
        self.channel
    }

    /// `Path`: a file in the home.
    pub fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn claim_channel(&self, home: Option<&Path>) -> Result<()> {
        let want = channel_name(self.channel);
        match fs::read(self.path(CHANNEL_FILE)) {
            Ok(b) => self.check_claim(&b, want),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let own_default = home.map(|h| default_dir_in(self.channel, h));
                if self.path("identity.json").exists()
                    && !own_default.is_some_and(|o| same_path(&self.dir, &o))
                {
                    return Err(StoreError::Refused(format!(
                        "{} holds a Pen 2 node but no channel record; if it is this {}'s node, run: echo {} > {}",
                        self.dir.display(),
                        binary(self.channel),
                        want,
                        self.path(CHANNEL_FILE).display()
                    )));
                }
                self.claim_once(want)
            }
            Err(e) => Err(e.into()),
        }
    }

    fn check_claim(&self, b: &[u8], want: &str) -> Result<()> {
        let got = String::from_utf8_lossy(b);
        let got = got.trim();
        if got != want {
            return Err(StoreError::Refused(format!(
                "{} belongs to the {} Pen 2 node; this {} is the {} one",
                self.dir.display(),
                got,
                binary(self.channel),
                want
            )));
        }
        Ok(())
    }

    /// `claimOnce`: the record is written whole to a temporary file and hard-linked into place, so of two builds
    /// claiming one new folder exactly one wins and the other reads the winner's record.
    fn claim_once(&self, want: &str) -> Result<()> {
        let (tmp, mut f) = atomic::create_temp(&self.dir, &format!(".{CHANNEL_FILE}.tmp"))?;
        let written = io::Write::write_all(&mut f, format!("{want}\n").as_bytes());
        drop(f);
        let linked = written.and_then(|()| match fs::hard_link(&tmp, self.path(CHANNEL_FILE)) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Ok(()),
            other => other,
        });
        let _ = fs::remove_file(&tmp);
        linked?;
        let b = fs::read(self.path(CHANNEL_FILE))?;
        self.check_claim(&b, want)
    }

    /// `Lock`: the exclusive writer lock on `state.lock`, waiting for it.
    pub fn lock(&self) -> Result<LockGuard> {
        lock::wait_lock(&self.path(STATE_LOCK))
    }

    /// `TryLock(daemon.lock)`: the daemon's lock without waiting.
    pub fn try_lock_daemon(&self) -> Result<LockGuard> {
        lock::try_lock(&self.path(DAEMON_LOCK))
    }

    /// Whether marker file `name` exists (Go's `os.Stat` that is not a not-exist error).
    pub fn has(&self, name: &str) -> io::Result<bool> {
        match fs::metadata(self.path(name)) {
            Ok(_) => Ok(true),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(false),
            Err(e) => Err(e),
        }
    }

    /// Removes `name`; a missing file is not an error.
    pub fn remove(&self, name: &str) -> io::Result<()> {
        match fs::remove_file(self.path(name)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
}

#[cfg(unix)]
fn create_private_dir_all(d: &Path) -> io::Result<()> {
    use std::os::unix::fs::DirBuilderExt as _;
    fs::DirBuilder::new().recursive(true).mode(0o700).create(d)
}

#[cfg(not(unix))]
fn create_private_dir_all(d: &Path) -> io::Result<()> {
    fs::create_dir_all(d)
}

/// `RestrictDir`: usable by its owner only (0700; one protected, inheritable ACE for this user on Windows).
#[cfg(unix)]
pub fn restrict_dir(d: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(d, fs::Permissions::from_mode(0o700))
}

/// `RestrictFile`: readable and writable by its owner only (0600; one ACE for this user on Windows).
#[cfg(unix)]
pub fn restrict_file(p: &Path) -> io::Result<()> {
    use std::os::unix::fs::PermissionsExt as _;
    fs::set_permissions(p, fs::Permissions::from_mode(0o600))
}

/// `OwnerOnly`: `p` grants nothing to anyone but its owner.
#[cfg(unix)]
pub fn owner_only(p: &Path) -> io::Result<bool> {
    use std::os::unix::fs::PermissionsExt as _;
    Ok(fs::metadata(p)?.permissions().mode() & 0o077 == 0)
}

#[cfg(windows)]
pub use crate::private_windows::{owner_only, restrict_dir, restrict_file};
