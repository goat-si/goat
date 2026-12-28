//! Images and videos an aside CLI turn left in the artifacts folder of its session.
//!
//! The CLI prints text only. Nothing else of Aside's data folder is opened here.

use std::collections::BTreeMap;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use goat2_engine_api::tool_media::image_mime_for_name;
use serde_json::{Value, json};

use crate::config::AsideAcpConfig;
use crate::local_models::account_folder;
use crate::media::{Image, ImageBudget, MAX_IMAGE_BYTES, tool_content};

/// Most entries read of one folder.
const MAX_ENTRIES: usize = 4096;
/// Most files named by path in one report.
const MAX_LINES: usize = 20;
/// File times can lag the clock, by up to two seconds on some file systems.
const TIME_SLACK: Duration = Duration::from_secs(2);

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
    /// False when the folder has more entries than were read.
    complete: bool,
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: SystemTime,
    inode: u64,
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
            let folder = sessions.join(id).join("artifacts");
            (id.to_owned(), Listing::read(&folder))
        });
        Some(Self {
            sessions,
            started: SystemTime::now(),
            resumed,
        })
    }

    /// The updates that show what the turn added or changed. Empty without any.
    pub(crate) fn updates(self, session_id: &str) -> Vec<Value> {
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

    fn new_content(self, session_id: &str) -> Vec<Value> {
        if !is_session_id(session_id) {
            return Vec::new();
        }
        let path = self.sessions.join(session_id).join("artifacts");
        let Ok(folder) = Folder::open(&path) else {
            return Vec::new();
        };
        let before = match self.resumed {
            Some((id, listing)) if id == session_id => listing,
            // Aside went on with another session than asked: only the times tell what is new.
            Some(_) => Listing::default(),
            // A session the turn created had nothing before.
            None => Listing {
                complete: true,
                ..Listing::default()
            },
        };
        let since = self.started.checked_sub(TIME_SLACK);
        let mut new: Vec<(String, Stamp)> = Listing::read(&path)
            .files
            .into_iter()
            .filter(|(name, stamp)| match before.files.get(name) {
                Some(old) => old != stamp,
                None => before.complete || since.is_some_and(|since| stamp.modified >= since),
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
    /// The images and videos directly in a folder, links left out. A folder that is not there is empty.
    fn read(folder: &Path) -> Self {
        let mut listing = Self {
            complete: true,
            ..Self::default()
        };
        let Ok(entries) = std::fs::read_dir(folder) else {
            return listing;
        };
        for (index, entry) in entries.flatten().enumerate() {
            if index >= MAX_ENTRIES {
                listing.complete = false;
                break;
            }
            let Ok(name) = entry.file_name().into_string() else {
                continue;
            };
            if name.chars().any(char::is_control)
                || !(image_mime_for_name(&name).is_some() || is_video(&name))
            {
                continue;
            }
            // Of the entry itself, never of what a link points at.
            if let Ok(meta) = entry.metadata()
                && meta.is_file()
                && let Ok(modified) = meta.modified()
            {
                let stamp = Stamp {
                    len: meta.len(),
                    modified,
                    inode: inode(&meta),
                };
                listing.files.insert(name, stamp);
            }
        }
        listing
    }
}

/// An artifacts folder reached from / without following a link.
struct Folder {
    #[cfg(unix)]
    open: std::os::fd::OwnedFd,
}

impl Folder {
    #[cfg(unix)]
    fn open(path: &Path) -> io::Result<Self> {
        let open = goat2_engine_api::tool_media::anchored::open_root(path)?;
        Ok(Self { open })
    }

    #[cfg(not(unix))]
    fn open(path: &Path) -> io::Result<Self> {
        if path.canonicalize()? == path {
            Ok(Self {})
        } else {
            Err(io::ErrorKind::InvalidInput.into())
        }
    }

    #[cfg(unix)]
    fn read_image(&self, name: &str) -> Option<Image> {
        use std::io::Read;
        use std::os::unix::fs::MetadataExt;
        let file = goat2_engine_api::tool_media::anchored::open_file_at(&self.open, name).ok()?;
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

    /// Windows has no open relative to a folder, so images are named by path only there.
    #[cfg(not(unix))]
    fn read_image(&self, _name: &str) -> Option<Image> {
        None
    }
}

#[cfg(unix)]
fn inode(meta: &std::fs::Metadata) -> u64 {
    std::os::unix::fs::MetadataExt::ino(meta)
}

#[cfg(not(unix))]
fn inode(_meta: &std::fs::Metadata) -> u64 {
    0
}

fn is_video(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(stem, extension)| {
        !stem.is_empty()
            && ["mp4", "webm", "mov"]
                .iter()
                .any(|known| extension.eq_ignore_ascii_case(known))
    })
}

fn is_session_id(id: &str) -> bool {
    (1..=128).contains(&id.len())
        && id
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
}
