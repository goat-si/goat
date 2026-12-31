//! Images and videos an aside CLI turn left in the artifacts folder of its session, and the images it displayed.
//!
//! The CLI prints text only. Nothing else of Aside's data folder is opened here. The folder of displayed images
//! also holds saved command output, so only the files the CLI names are opened there and it is never listed.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

#[cfg(unix)]
use goat2_engine_api::tool_media::anchored;
use goat2_engine_api::tool_media::{image_mime_for_name, is_plain_name};
use serde_json::{Value, json};

use crate::config::AsideAcpConfig;
use crate::local_models::account_folder;
use crate::media::{Image, ImageBudget, MAX_IMAGE_BYTES, MAX_IMAGES, tool_content};

/// Most entries read of one folder.
const MAX_ENTRIES: usize = 65_536;
/// Most files named by path in one report.
const MAX_LINES: usize = 20;
/// File times lag the clock a little.
const TIME_SLACK: Duration = Duration::from_millis(100);

/// The artifacts as they were when a turn began.
pub(crate) struct ArtifactWatch {
    /// <home>/u/<account>/sessions, below the real path of the home folder.
    sessions: PathBuf,
    started: SystemTime,
    resumed: Option<(String, Listing)>,
}

#[derive(Default)]
struct Listing {
    files: BTreeMap<String, Stamp>,
    /// Every entry was read, so a file not listed was not there.
    complete: bool,
}

struct Stamp {
    len: u64,
    modified: SystemTime,
    inode: u64,
    /// When the entry last changed. Unlike the time above, a copy cannot keep an older one.
    changed: SystemTime,
}

impl Stamp {
    fn same_content(&self, other: &Self) -> bool {
        (self.len, self.modified, self.inode) == (other.len, other.modified, other.inode)
    }
}

impl ArtifactWatch {
    /// None when Aside runs on another machine or has no data folder here.
    pub(crate) fn start(config: &AsideAcpConfig, resumed: Option<&str>) -> Option<Self> {
        let home = config.aside_home.as_deref()?;
        if !config.on_this_machine() {
            return None;
        }
        let account = account_folder(home, config.account.as_deref())?;
        let sessions = home
            .canonicalize()
            .ok()?
            .join("u")
            .join(account)
            .join("sessions");
        let resumed = resumed.filter(|id| is_session_id(id)).map(|id| {
            let listing = session_folder(&sessions, id)
                .map(|folder| Listing::before(&folder.join("artifacts")));
            (id.to_owned(), listing.unwrap_or_default())
        });
        Some(Self {
            sessions,
            started: SystemTime::now(),
            resumed,
        })
    }

    /// The updates that show what the turn added or changed. Empty without any.
    pub(crate) fn updates(&self, session_id: &str) -> Vec<Value> {
        let content = self.new_content(session_id);
        if content.is_empty() {
            return Vec::new();
        }
        let id = format!("aside-artifacts-{}", uuid::Uuid::new_v4().simple());
        vec![
            json!({
                "sessionUpdate": "tool_call",
                "toolCallId": id,
                "title": "Artifacts",
                "kind": "other",
                "status": "in_progress"
            }),
            json!({
                "sessionUpdate": "tool_call_update",
                "toolCallId": id,
                "status": "completed",
                "content": content
            }),
        ]
    }

    /// The images the CLI says it saved what this session displayed to, as far as they are new, with their paths.
    pub(crate) fn displayed(&self, session_id: &str, paths: Vec<String>) -> Vec<(String, Image)> {
        let mut budget = ImageBudget::default();
        let Some(session) = session_folder(&self.sessions, session_id) else {
            return Vec::new();
        };
        let read = |path: &Path| {
            let name = path.file_name()?.to_str()?;
            let folder = path.parent()?.parent()?;
            let ours = path.parent()?.file_name()? == ".internal"
                && folder.file_name() == session.file_name()
                && folder.parent()?.canonicalize().ok()? == self.sessions;
            // Another name is a file the agent saved there itself, without displaying it.
            let displayed = name.starts_with("repl-display-") && is_plain_name(name);
            if !ours || !displayed || image_mime_for_name(name).is_none() {
                return None;
            }
            let folder = Folder::open(&session.join(".internal")).ok()?;
            let is_new = folder.stamp(name)?.changed >= self.started.checked_sub(TIME_SLACK)?;
            is_new.then(|| folder.read_image(name)).flatten()
        };
        let images = paths.into_iter().take(MAX_IMAGES).filter_map(|path| {
            let image = read(Path::new(&path))?;
            budget.admit(image.bytes.len()).ok()?;
            Some((path, image))
        });
        images.collect()
    }

    fn new_content(&self, session_id: &str) -> Vec<Value> {
        let Some(session) = session_folder(&self.sessions, session_id) else {
            return Vec::new();
        };
        let path = session.join("artifacts");
        let Ok(folder) = Folder::open(&path) else {
            return Vec::new();
        };
        // Without a list for this very session, only the times tell what is new.
        let none = Listing::default();
        let before = match &self.resumed {
            Some((id, listing)) if id == session_id => listing,
            _ => &none,
        };
        let since = self.started.checked_sub(TIME_SLACK);
        let mut new: Vec<(String, Stamp)> = Listing::read(&folder)
            .files
            .into_iter()
            .filter(|(name, stamp)| match before.files.get(name) {
                Some(old) => !old.same_content(stamp),
                None => before.complete || since.is_some_and(|since| stamp.changed >= since),
            })
            .collect();
        // The newest files matter most when not all fit.
        new.sort_by(|a, b| (b.1.modified, &b.0).cmp(&(a.1.modified, &a.0)));

        let mut budget = ImageBudget::default();
        let (mut images, mut lines) = (Vec::new(), Vec::new());
        for (name, stamp) in new {
            let kind = if image_mime_for_name(&name).is_some() {
                let fits = cfg!(unix) && stamp.len <= MAX_IMAGE_BYTES as u64;
                if fits {
                    let Some(image) = folder.read_image(&name) else {
                        continue;
                    };
                    if budget.admit(image.bytes.len()).is_ok() {
                        images.push(image);
                        continue;
                    }
                }
                "image"
            } else {
                "video"
            };
            lines.push(format!("Saved {kind}: {}", path.join(&name).display()));
        }
        if images.is_empty() && lines.is_empty() {
            return Vec::new();
        }
        images.reverse();
        let more = lines.len().saturating_sub(MAX_LINES);
        lines.truncate(MAX_LINES);
        lines.reverse();
        if more > 0 {
            lines.push(format!("and {more} more"));
        }
        tool_content(&lines.join("\n"), &images)
    }
}

impl Listing {
    /// The list of a folder before the turn. Complete and empty when there is no such folder yet.
    fn before(path: &Path) -> Self {
        match Folder::open(path) {
            Ok(folder) => Self::read(&folder),
            Err(error) => Self {
                complete: error.kind() == io::ErrorKind::NotFound,
                ..Self::default()
            },
        }
    }

    /// The images and videos directly in a folder, links left out.
    fn read(folder: &Folder) -> Self {
        let Ok((names, complete)) = folder.names() else {
            return Self::default();
        };
        let files = names
            .into_iter()
            .filter(|name| !name.chars().any(char::is_control))
            .filter(|name| image_mime_for_name(name).is_some() || is_video(name))
            .filter_map(|name| folder.stamp(&name).map(|stamp| (name, stamp)))
            .collect();
        Self { files, complete }
    }
}

/// An artifacts folder reached from / without following a link. Its entries are listed, examined and
/// opened through the descriptor held here.
#[cfg(unix)]
struct Folder {
    open: std::os::fd::OwnedFd,
}

#[cfg(unix)]
impl Folder {
    fn open(path: &Path) -> io::Result<Self> {
        let open = anchored::open_root(path)?;
        Ok(Self { open })
    }

    /// The names of the entries, and whether these are all.
    fn names(&self) -> io::Result<(Vec<String>, bool)> {
        use std::os::fd::{AsRawFd, IntoRawFd};
        let copy = self.open.try_clone()?;
        // SAFETY: a valid descriptor of a folder. The stream owns it from here on when this succeeds.
        let stream = unsafe { libc::fdopendir(copy.as_raw_fd()) };
        if stream.is_null() {
            return Err(io::Error::last_os_error());
        }
        let _ = copy.into_raw_fd();
        let mut names = Vec::new();
        let mut complete = true;
        for count in 0.. {
            // SAFETY: the stream is open, and only this thread reads it.
            let entry = unsafe { libc::readdir(stream) };
            if entry.is_null() {
                break;
            }
            if count == MAX_ENTRIES {
                complete = false;
                break;
            }
            // SAFETY: the entry and its NUL-terminated name are valid until the next readdir.
            let name = unsafe { std::ffi::CStr::from_ptr((*entry).d_name.as_ptr()) };
            names.extend(name.to_str().ok().map(str::to_owned));
        }
        // SAFETY: opened above and not used again.
        unsafe { libc::closedir(stream) };
        Ok((names, complete))
    }

    /// None for anything but a regular file. A link is not followed.
    fn stamp(&self, name: &str) -> Option<Stamp> {
        let stat = anchored::stat_at(&self.open, name).ok()?;
        if stat.st_mode & libc::S_IFMT != libc::S_IFREG {
            return None;
        }
        let time = |seconds: i64, nanos: i64| {
            let since = Duration::new(seconds.try_into().ok()?, nanos.try_into().ok()?);
            SystemTime::UNIX_EPOCH.checked_add(since)
        };
        Some(Stamp {
            len: stat.st_size.try_into().ok()?,
            modified: time(stat.st_mtime, stat.st_mtime_nsec)?,
            inode: stat.st_ino,
            changed: time(stat.st_ctime, stat.st_ctime_nsec)?,
        })
    }

    fn read_image(&self, name: &str) -> Option<Image> {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let file = anchored::open_file_at(&self.open, name).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() || meta.nlink() != 1 {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(MAX_IMAGE_BYTES as u64 + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        Image::from_bytes(bytes).ok()
    }
}

/// Windows has no open relative to a folder, so nothing in it is read: files are named by path only.
#[cfg(not(unix))]
struct Folder {
    path: PathBuf,
}

#[cfg(not(unix))]
impl Folder {
    fn open(path: &Path) -> io::Result<Self> {
        if path.canonicalize()? != path {
            return Err(io::ErrorKind::InvalidInput.into());
        }
        Ok(Self {
            path: path.to_owned(),
        })
    }

    fn names(&self) -> io::Result<(Vec<String>, bool)> {
        let mut entries = std::fs::read_dir(&self.path)?;
        let names = (&mut entries)
            .take(MAX_ENTRIES)
            .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
            .collect();
        Ok((names, entries.next().is_none()))
    }

    fn stamp(&self, name: &str) -> Option<Stamp> {
        let meta = self.path.join(name).symlink_metadata().ok()?;
        let modified = meta.modified().ok()?;
        meta.is_file().then(|| Stamp {
            len: meta.len(),
            modified,
            inode: 0,
            changed: meta.created().map_or(modified, |made| made.max(modified)),
        })
    }

    fn read_image(&self, _name: &str) -> Option<Image> {
        None
    }
}

fn is_video(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && ["mp4", "webm", "mov"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

/// The one folder of a session, named by its id or by a date, "_" and the id.
fn session_folder(sessions: &Path, id: &str) -> Option<PathBuf> {
    if !is_session_id(id) {
        return None;
    }
    let mut found = std::fs::read_dir(sessions).ok()?.filter_map(|entry| {
        let name = entry.ok()?.file_name().into_string().ok()?;
        let start = name.strip_suffix(id)?;
        let is_date =
            |date: &str| date.len() == 10 && date.chars().all(|c| c.is_ascii_digit() || c == '-');
        (start.is_empty() || start.strip_suffix('_').is_some_and(is_date)).then_some(name)
    });
    let name = found.next()?;
    found.next().is_none().then(|| sessions.join(name))
}

/// Whether the file at an absolute path is still the one that was there at that time. Nothing is opened, as macOS
/// may ask the person when a program opens one of their folders.
pub(crate) fn is_unchanged(path: &str, since: SystemTime) -> bool {
    let path = Path::new(path);
    let Ok(meta) = path.symlink_metadata() else {
        return false;
    };
    #[cfg(unix)]
    let changed = {
        use std::os::unix::fs::MetadataExt;
        let nanos = i128::from(meta.ctime()) * 1_000_000_000 + i128::from(meta.ctime_nsec());
        let nanos = u64::try_from(nanos).ok();
        nanos.map(|nanos| SystemTime::UNIX_EPOCH + Duration::from_nanos(nanos))
    };
    #[cfg(not(unix))]
    let changed = meta.modified().ok().max(meta.created().ok());
    path.is_absolute() && meta.is_file() && changed.is_some_and(|changed| changed <= since)
}

fn is_session_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_session_that_was_not_listed_before_shows_only_what_the_turn_changed() {
        let home = tempfile::tempdir().expect("tempdir");
        let sessions = home.path().canonicalize().expect("home");
        let folder = sessions.join("ses_other/artifacts");
        std::fs::create_dir_all(&folder).expect("folder");
        std::fs::write(folder.join("a.png"), b"\x89PNG\r\n\x1a\nx").expect("image");
        let shown = |started: SystemTime, resumed: Option<&str>| {
            let watch = ArtifactWatch {
                sessions: sessions.clone(),
                started,
                resumed: resumed.map(|id| (id.to_owned(), Listing::default())),
            };
            watch.updates("ses_other").len()
        };
        let now = SystemTime::now();
        let later = now + Duration::from_secs(60);
        for resumed in [None, Some("ses_asked")] {
            assert_eq!(shown(now - Duration::from_secs(60), resumed), 2);
            assert_eq!(shown(later, resumed), 0, "there before the turn");
        }
    }

    #[test]
    fn a_linked_folder_is_not_listed() {
        let home = tempfile::tempdir().expect("tempdir");
        let home = home.path().canonicalize().expect("home");
        std::fs::create_dir(home.join("outside")).expect("folder");
        std::fs::write(home.join("outside/a.png"), b"x").expect("file");
        std::os::unix::fs::symlink(home.join("outside"), home.join("artifacts")).expect("link");
        let linked = Listing::before(&home.join("artifacts"));
        assert!(linked.files.is_empty() && !linked.complete);
        assert_eq!(Listing::before(&home.join("outside")).files.len(), 1);
        assert!(Listing::before(&home.join("absent")).complete);
    }
}
