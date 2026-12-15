//! Which attachment handles a board post may carry.
//!
//! A post names attachments by handle (`att_<id>`), never by path. The host admits a handle only when
//! it names a file the board owner's thread already holds: `<threads root>/<owner>/blobs/<handle>`.
//! Anything else fails closed: an unknown handle, a handle that is not a plain file name, a symlink,
//! a folder or other special file, a file over the board's attachment size limit, or a file whose text
//! the secret ruleset recognises.

use std::fs::{File, OpenOptions};
use std::io::Read;
use std::path::{Path, PathBuf};

use goat2_board::store::layout::BoardLayout;
use goat2_board::validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
use goat2_contracts::{BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BoardAttachmentId, BoardId};

/// Folder of a thread's stored attachment bytes (the same name uploads use).
pub const THREAD_BLOBS_DIR: &str = "blobs";

/// Longest handle accepted after the `att_` prefix (the engine's own limit).
const HANDLE_BODY_MAX: usize = 96;

/// The host's attachment admission, scoped to the board a post goes to: a handle is looked up in that
/// board's owner thread only, so one thread's post can never name another thread's files.
pub trait BoardAttachments: Send + Sync + 'static {
    /// The admission for the handles named in one post to `board`.
    fn for_board(&self, board: &BoardId) -> Box<dyn AttachmentAdmission>;
}

/// Admits nothing: every post with an attachment is refused.
impl BoardAttachments for NoAttachments {
    fn for_board(&self, _: &BoardId) -> Box<dyn AttachmentAdmission> {
        Box::new(NoAttachments)
    }
}

/// [BoardAttachments] over the host's threads folder: `<threads root>/<owner>/blobs/<handle>`.
#[derive(Debug, Clone)]
pub struct ThreadBlobAttachments {
    threads_root: PathBuf,
}

impl ThreadBlobAttachments {
    /// Admission over `threads_root` (the folder the thread store keeps threads in). Touches nothing.
    pub fn new(threads_root: PathBuf) -> Self {
        Self { threads_root }
    }
}

impl BoardAttachments for ThreadBlobAttachments {
    fn for_board(&self, board: &BoardId) -> Box<dyn AttachmentAdmission> {
        // The board layout validates the owner id (one plain path component), so the owner folder
        // is always directly under the threads root.
        let owner_dir = board
            .owner_thread_id()
            .and_then(|owner| BoardLayout::for_owner(&self.threads_root, &owner).ok())
            .and_then(|layout| layout.dir.parent().map(Path::to_path_buf));
        match owner_dir {
            Some(owner_dir) => Box::new(OwnerBlobs { owner_dir }),
            None => Box::new(NoAttachments),
        }
    }
}

/// The admission for one owner thread's `blobs/` folder.
struct OwnerBlobs {
    owner_dir: PathBuf,
}

impl AttachmentAdmission for OwnerBlobs {
    fn admitted(&self, id: &BoardAttachmentId) -> Option<AdmittedAttachment> {
        if !is_plain_handle(id.as_str()) {
            return None;
        }
        // The owner and blobs folders must be real folders: a symlink could point outside the
        // thread folder.
        let blobs = self.owner_dir.join(THREAD_BLOBS_DIR);
        if !is_real_dir(&self.owner_dir) || !is_real_dir(&blobs) {
            return None;
        }
        let path = blobs.join(id.as_str());
        // Refuse symlinks, folders, FIFOs and devices before opening anything.
        if !std::fs::symlink_metadata(&path).ok()?.file_type().is_file() {
            return None;
        }
        let mut file = open_no_follow(&path).ok()?;
        let meta = file.metadata().ok()?;
        if !meta.is_file() {
            return None;
        }
        if meta.len() > BOARD_ATTACHMENTS_MAX_TOTAL_BYTES {
            // Too large to post and never scanned, so it is not cleared as free of secrets either.
            return Some(AdmittedAttachment {
                size_bytes: meta.len(),
                regular_file: true,
                secret_like: true,
            });
        }
        let mut bytes = Vec::new();
        file.by_ref()
            .take(BOARD_ATTACHMENTS_MAX_TOTAL_BYTES + 1)
            .read_to_end(&mut bytes)
            .ok()?;
        // The file may have grown since the size check: what was read is what counts.
        let size_bytes = u64::try_from(bytes.len()).ok()?;
        let text = String::from_utf8_lossy(&bytes);
        Some(AdmittedAttachment {
            size_bytes,
            regular_file: true,
            secret_like: size_bytes > BOARD_ATTACHMENTS_MAX_TOTAL_BYTES
                || goat2_secret_redaction::redact_text(&text) != text,
        })
    }
}

/// `att_` followed by 1..=96 ASCII letters, digits, `_` or `-`: always one plain file name.
fn is_plain_handle(id: &str) -> bool {
    id.strip_prefix("att_").is_some_and(|body| {
        !body.is_empty()
            && body.len() <= HANDLE_BODY_MAX
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|meta| meta.file_type().is_dir())
}

/// Open for reading without following a final symlink (one swapped in after the check) and without
/// blocking on a FIFO.
fn open_no_follow(path: &Path) -> std::io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        options.custom_flags(libc::O_NOFOLLOW | libc::O_NONBLOCK);
    }
    #[cfg(windows)]
    {
        use std::os::windows::fs::OpenOptionsExt;
        // FILE_FLAG_OPEN_REPARSE_POINT: open a reparse point itself, never its target.
        options.custom_flags(0x0020_0000);
    }
    options.open(path)
}
