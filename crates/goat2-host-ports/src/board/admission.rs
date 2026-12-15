//! Which attachment handles a board post may carry.
//!
//! A post names attachments by handle (`att_<id>`), never by path. The host admits a handle only when
//! the board owner's thread holds a finished attachment under that id ([AttachmentBlobIndex], the
//! thread's upload record, which names the stored file `blobs/<id><ext>`), and that file is a plain
//! file inside the owner's `blobs/` folder. Anything else fails closed: an unknown handle, a handle that
//! is not a plain name, a link anywhere on the way, a folder or other special file, a file over the
//! board's attachment size limit, or a file whose text the secret ruleset recognises.
//!
//! The file is opened by walking held folders from the threads root without following any link
//! (`goat2_host_assets::files::anchored`), so a folder swapped for a link between steps fails the open.
//! Windows has no such walk yet, so it admits no attachment (fails closed).
//!
//! A post's attachments are also kept from the upload sweep: [BoardAttachments::hold_for_post] marks
//! them sent in the owner's upload record before the post is written (the rule a thread's own inputs
//! follow), and a post refused before it was written gives the hold back.

use std::fs::File;
use std::io::Read;
use std::path::PathBuf;
use std::sync::Arc;

use goat2_board::store::layout::BoardLayout;
use goat2_board::validate::{AdmittedAttachment, AttachmentAdmission, NoAttachments};
use goat2_board::{BoardError, BoardResult};
use goat2_contracts::{BOARD_ATTACHMENTS_MAX_TOTAL_BYTES, BoardAttachmentId, BoardId, ThreadId};
use goat2_host_assets::assets::uploads::AttachmentUploads;

/// Folder of a thread's stored attachment bytes (the same name uploads use).
pub const THREAD_BLOBS_DIR: &str = "blobs";

/// Longest handle accepted after the `att_` prefix (the engine's own limit).
const HANDLE_BODY_MAX: usize = 96;

/// The host's attachment admission, scoped to the board a post goes to: a handle is looked up in that
/// board's owner thread only, so one thread's post can never name another thread's files.
pub trait BoardAttachments: Send + Sync + 'static {
    /// The admission for the handles named in one post to `board`.
    fn for_board(&self, board: &BoardId) -> Box<dyn AttachmentAdmission>;
    /// Keeps the attachments `ids` of a post to `board` (`key`: the post's retry identity) from
    /// being swept before the post is written. None when nothing needed a new mark; an error when
    /// they cannot be kept, and then the post must not be written.
    fn hold_for_post(
        &self,
        board: &BoardId,
        ids: &[BoardAttachmentId],
        key: &str,
    ) -> BoardResult<Option<AttachmentHold>>;
    /// Gives back the hold of a post refused before it was written.
    fn release(&self, hold: AttachmentHold);
}

/// The marks one post's hold made: undone, and only these, when the post is refused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentHold {
    pub thread: ThreadId,
    pub ids: Vec<String>,
    pub key: String,
    pub at: u64,
}

/// Admits nothing: every post with an attachment is refused.
impl BoardAttachments for NoAttachments {
    fn for_board(&self, _: &BoardId) -> Box<dyn AttachmentAdmission> {
        Box::new(NoAttachments)
    }

    fn hold_for_post(
        &self,
        _: &BoardId,
        ids: &[BoardAttachmentId],
        _: &str,
    ) -> BoardResult<Option<AttachmentHold>> {
        if ids.is_empty() {
            return Ok(None);
        }
        Err(BoardError::AttachmentRejected(
            "attachments are not accepted".into(),
        ))
    }

    fn release(&self, _: AttachmentHold) {}
}

/// Where a thread's finished attachments are stored.
pub trait AttachmentBlobIndex: Send + Sync + 'static {
    /// The file name inside `<thread>/blobs/` of the finished attachment `id` of `thread`; None when
    /// the thread holds no such attachment (never uploaded, unfinished, discarded or swept).
    fn blob_name(&self, thread: &ThreadId, id: &str) -> Option<String>;
    /// Marks the finished attachments `ids` of `thread` sent for the input `key`, before that input
    /// is written, so the upload sweep leaves them: the ids newly marked and the time of the mark.
    /// None when one is not a finished attachment of the thread or the mark was not written.
    fn keep(&self, thread: &ThreadId, ids: &[String], key: &str) -> Option<(Vec<String>, u64)>;
    /// Undoes [Self::keep]'s marks made for `key` at `at` (its input was refused before it was
    /// written); a mark another input shares stays.
    fn unkeep(&self, thread: &ThreadId, ids: &[String], key: &str, at: u64);
}

/// The thread's upload record names the blob (`blobs/<id><ext>`) and holds the sent marks.
impl AttachmentBlobIndex for AttachmentUploads {
    fn blob_name(&self, thread: &ThreadId, id: &str) -> Option<String> {
        let (attachment, _sha256) = self.stored_upload(thread, id)?;
        let path = attachment.blob?.path;
        path.strip_prefix("blobs/").map(str::to_owned)
    }

    fn keep(&self, thread: &ThreadId, ids: &[String], key: &str) -> Option<(Vec<String>, u64)> {
        let attachments = ids
            .iter()
            .map(|id| {
                self.stored_upload(thread, id)
                    .map(|(attachment, _)| attachment)
            })
            .collect::<Option<Vec<_>>>()?;
        let resolved = self
            .resolve_for_send(Some(thread), &attachments, true, Some(key))
            .ok()?;
        Some((resolved.marked, resolved.marked_at))
    }

    fn unkeep(&self, thread: &ThreadId, ids: &[String], key: &str, at: u64) {
        self.undo_sent(thread, ids, key, at);
    }
}

/// [BoardAttachments] over the host's threads folder and its threads' attachment records.
#[derive(Clone)]
pub struct ThreadBlobAttachments {
    threads_root: PathBuf,
    index: Arc<dyn AttachmentBlobIndex>,
}

impl ThreadBlobAttachments {
    /// Admission over `threads_root` (the folder the thread store keeps threads in). Touches nothing.
    pub fn new(threads_root: PathBuf, index: Arc<dyn AttachmentBlobIndex>) -> Self {
        Self {
            threads_root,
            index,
        }
    }
}

impl BoardAttachments for ThreadBlobAttachments {
    fn for_board(&self, board: &BoardId) -> Box<dyn AttachmentAdmission> {
        match self.owner(board) {
            Some(owner) => Box::new(OwnerBlobs {
                threads_root: self.threads_root.clone(),
                owner,
                index: Arc::clone(&self.index),
            }),
            None => Box::new(NoAttachments),
        }
    }

    fn hold_for_post(
        &self,
        board: &BoardId,
        ids: &[BoardAttachmentId],
        key: &str,
    ) -> BoardResult<Option<AttachmentHold>> {
        if ids.is_empty() {
            return Ok(None);
        }
        let owner = self
            .owner(board)
            .ok_or_else(|| BoardError::InvalidInput("invalid board id".into()))?;
        if !ids.iter().all(|id| is_plain_handle(id.as_str())) {
            return Err(BoardError::AttachmentRejected("invalid handle".into()));
        }
        let ids: Vec<String> = ids.iter().map(|id| id.as_str().to_owned()).collect();
        let (marked, at) = self.index.keep(&owner, &ids, key).ok_or_else(|| {
            BoardError::AttachmentRejected("unknown handle, or it could not be kept".into())
        })?;
        Ok((!marked.is_empty()).then(|| AttachmentHold {
            thread: owner,
            ids: marked,
            key: key.to_owned(),
            at,
        }))
    }

    fn release(&self, hold: AttachmentHold) {
        self.index
            .unkeep(&hold.thread, &hold.ids, &hold.key, hold.at);
    }
}

impl ThreadBlobAttachments {
    /// The board's owner thread; the board layout validates it is one plain folder name.
    fn owner(&self, board: &BoardId) -> Option<ThreadId> {
        board
            .owner_thread_id()
            .filter(|owner| BoardLayout::for_owner(&self.threads_root, owner).is_ok())
    }
}

/// The admission for one owner thread's attachments.
struct OwnerBlobs {
    threads_root: PathBuf,
    owner: ThreadId,
    index: Arc<dyn AttachmentBlobIndex>,
}

impl AttachmentAdmission for OwnerBlobs {
    fn admitted(&self, id: &BoardAttachmentId) -> Option<AdmittedAttachment> {
        if !is_plain_handle(id.as_str()) {
            return None;
        }
        let name = self.index.blob_name(&self.owner, id.as_str())?;
        if !is_plain_name(&name) {
            return None;
        }
        let mut file = open_blob(&self.threads_root, &self.owner, &name).ok()?;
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

/// `att_` followed by 1..=96 ASCII letters, digits, `_` or `-`.
fn is_plain_handle(id: &str) -> bool {
    id.strip_prefix("att_").is_some_and(|body| {
        !body.is_empty()
            && body.len() <= HANDLE_BODY_MAX
            && body
                .bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-')
    })
}

/// One file name: no separator, not hidden, not `.` or `..`.
fn is_plain_name(name: &str) -> bool {
    !name.is_empty()
        && !name.starts_with('.')
        && !name.contains(['/', '\\'])
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
}

/// `<threads root>/<owner>/blobs/<name>` for reading, through no link (non-blocking: a FIFO cannot
/// hang the caller; the caller checks the kind).
#[cfg(unix)]
fn open_blob(
    threads_root: &std::path::Path,
    owner: &ThreadId,
    name: &str,
) -> std::io::Result<File> {
    use goat2_host_assets::files::anchored::{hold_root, open_dir_at, open_file_at};
    use std::ffi::OsStr;
    let (_, root) = hold_root(threads_root)?;
    let owner_dir = open_dir_at(&root, OsStr::new(owner.as_str()))?;
    let blobs = open_dir_at(&owner_dir, OsStr::new(THREAD_BLOBS_DIR))?;
    open_file_at(&blobs, OsStr::new(name))
}

/// Windows has no walk through held folders here: a parent folder swapped for a junction between a
/// check and the open would lead outside the thread, so no attachment is admitted.
#[cfg(not(unix))]
fn open_blob(_: &std::path::Path, _: &ThreadId, _: &str) -> std::io::Result<File> {
    Err(std::io::Error::new(
        std::io::ErrorKind::Unsupported,
        "board attachments need a link-free open, which this platform lacks",
    ))
}
