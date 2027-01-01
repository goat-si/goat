//! Files an agent names by path to send to another thread or machine (lane AT,
//! docs/design/agent-attachments.md "Boundary").
//!
//! A thread may send only files inside its own roots: its workspace or worktree, its own thread folder
//! (with `blobs/` and `artifacts/`, but never the host's own state in it: [is_host_owned_entry]) and
//! its `GOAT_SCRATCH` folder. [Roots::hold] resolves each root once,
//! checks where it really is (a data folder must stay inside the host's own folder, a workspace must
//! not be a filesystem root, the home folder, a temp folder, a GOAT data folder or a credential
//! store) and, on Unix, holds it open along its link-free path ([crate::files::anchored::open_root]),
//! so a root or one of its ancestors swapped for a link before or after the check cannot widen the
//! boundary. [admit] then opens a file below a held root one name at a time without following any
//! link (Unix), or opens it without following a final reparse point and checks the real path of the
//! opened handle (Windows). Every byte hashed or sent is read from that one handle.
//!
//! This stops accidental leaks and a peer asking for files of a thread it may not read; it is not a
//! sandbox against the local agent, which already runs with its thread's runtime mode.

use std::ffi::OsStr;
use std::fs::File;
use std::io::{Read, Seek, SeekFrom};
use std::path::{Component, Path, PathBuf, Prefix, PrefixComponent};

use goat2_contracts::ChatAttachmentTypeKnown;
use goat2_contracts::attachment_upload::{AttachmentImageMimeType, AttachmentUploadRequest};
use goat2_contracts::limits::{ATTACHMENT_FILE_MAX_BYTES, ATTACHMENT_IMAGE_MAX_BYTES};
use goat2_engine_api::goat_turn::GoatTurnScan;
use goat2_host_kit::data_folders::FolderRefusal;
use goat2_host_kit::fenced_files::{FenceRule, FencedFiles, FencedFolder, VAULT_FENCE_REASON};
use sha2::{Digest, Sha256};

#[path = "agent_workspace_save.rs"]
mod workspace_save;

/// Most paths one call may attach (as `thread.send_attachments`).
pub const AGENT_ATTACHMENTS_MAX: usize = 8;

/// Maximum size for a local-only large attachment direct-path passthrough (1 GiB).
pub const DIRECT_PATH_PASSTHROUGH_MAX_BYTES: u64 = 1024 * 1024 * 1024;

/// Whether the target thread lives on this local machine or a remote Pen 2 peer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttachmentTargetLocality {
    /// Target thread runs on this machine: oversized non-secret, boundary-admitted files may use
    /// zero-copy direct-path passthrough instead of HTTP blob upload.
    LocalOnly,
    /// Target thread runs on a remote peer: direct-path passthrough is forbidden (remote peers
    /// cannot read local filesystem paths; caller must stay under cap or use `artifact.push`).
    Remote,
}

/// A validated local-only zero-copy reference for an oversized attachment (`> 50 MiB`, `<= 1 GiB`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DirectPathReference {
    pub path: PathBuf,
    pub name: String,
    pub kind: ChatAttachmentTypeKnown,
    pub mime_type: String,
    pub size_bytes: u64,
}

/// Outcome of [`admit_or_passthrough_local`].
#[derive(Debug)]
pub enum AdmitOutcome {
    /// Within standard attachment upload limits: carries the open handle + SHA-256 digest.
    Inline(AdmittedFile),
    /// Exceeded standard upload cap on a local target: carries the canonical validated local path
    /// without copying or hashing up to 1 GiB synchronously.
    DirectPathPassthrough(DirectPathReference),
}

/// What a root is, which decides how its real location is checked.
#[derive(Debug, Clone)]
pub enum RootKind {
    /// The thread's workspace or worktree.
    Workspace,
    /// A folder the host owns (`blobs/`, `artifacts/`, the scratch folder): its real location must
    /// stay inside the real location of `parent`.
    Owned { parent: PathBuf },
    /// The calling thread's own folder (`<data>/threads/<thread>`): its real location must be a
    /// direct child of the real `threads` folder, and the host's own state in it
    /// ([is_host_owned_entry]) is never admitted.
    ThreadFolder { threads: PathBuf },
    /// The person's home folder, for a full-access agent handing the person a file it made there
    /// (Downloads, Documents). Must be exactly [BoundaryPolicy::home]; hidden folders, application
    /// data and GOAT's own data in it are outside ([is_private_home_entry]).
    Home,
}

/// One root as the host knows it (before it is resolved).
#[derive(Debug, Clone)]
pub struct RootCandidate {
    pub path: PathBuf,
    pub kind: RootKind,
}

/// What a workspace root may not be. Verbatim and plain Windows paths compare alike.
pub struct BoundaryPolicy<'a> {
    /// The user's home folder.
    pub home: Option<&'a Path>,
    /// GOAT data folders (`~/.goat`, `~/.goat2`, `~/.goat2-dev`, this host's data dir).
    pub data_dirs: &'a [PathBuf],
    /// Managed worktree folders inside those data folders, where a workspace may live.
    pub managed_worktrees: &'a [PathBuf],
    /// Raw temp directories: too broad themselves, while a folder inside one may be a workspace.
    pub temp_roots: &'a [PathBuf],
}

struct HeldRoot {
    /// The spelling the host gave.
    lexical: PathBuf,
    /// Its real, link-free location (no verbatim prefix).
    real: PathBuf,
    /// A thread folder root: its first segment must not name host state.
    thread_folder: bool,
    /// The home folder: the GOAT data folders inside it, which it never reaches.
    home_except: Option<Vec<PathBuf>>,
    workspace: bool,
    guarded: Guarded,
    #[cfg(unix)]
    fd: std::os::fd::OwnedFd,
}

/// Who opens the files of a root.
enum Guarded {
    /// This module, because the sender runs without the Vault fence, or can read the root itself: a thread's own folder.
    No,
    /// The fence's guard.
    By(Box<FencedFolder>),
    Refused(FenceRule),
}

/// A thread's roots, resolved, checked and (on Unix) held open.
pub struct Roots {
    held: Vec<HeldRoot>,
}

/// Why a path cannot be sent. Messages never quote file contents.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdmitError {
    /// Not an absolute path, or one with `.`/`..` segments or control characters.
    Invalid,
    NotFound,
    Outside,
    Symlink,
    Secret,
    /// The host's own state in the thread folder (its log, card, checkpoints, uploads, temp files).
    HostFile,
    NotAFile,
    Empty,
    TooLarge {
        limit: u64,
    },
    /// The file could not be read, or changed while it was read.
    Unreadable,
    /// The file holds the id of a GOAT turn.
    TurnId,
    /// The sender runs behind the Vault fence, which hides the file.
    Fence(FenceRule),
}

impl AdmitError {
    /// The refusal's reason string.
    pub fn reason(self) -> &'static str {
        match self {
            Self::Invalid => "invalid_params",
            Self::NotFound => "attachment_not_found",
            Self::Outside => "attachment_outside_boundary",
            Self::Symlink => "attachment_symlink",
            Self::Secret => "attachment_secret_path",
            Self::HostFile => "attachment_host_file",
            Self::NotAFile => "not_a_file",
            Self::Empty => "empty_file",
            Self::TooLarge { .. } => "payload_too_large",
            Self::Unreadable => "attachment_unreadable",
            Self::TurnId => "attachment_holds_goat_turn",
            Self::Fence(_) => VAULT_FENCE_REASON,
        }
    }

    /// A readable refusal naming the file by its name only.
    pub fn message(self, name: &str) -> String {
        match self {
            Self::Invalid => format!("'{name}' is not an absolute path to a file"),
            Self::NotFound => format!("'{name}' does not exist"),
            Self::Outside => format!(
                "'{name}' is outside this thread's workspace, its thread folder and its scratch folder; copy it there first"
            ),
            Self::Symlink => {
                format!(
                    "'{name}' is reached through a link, which is not followed; copy the file instead"
                )
            }
            Self::Secret => {
                format!("'{name}' looks like a secret or credential file and is never sent")
            }
            Self::HostFile => format!(
                "'{name}' is GOAT's own record of this thread and is never sent; copy what you need to another file name"
            ),
            Self::NotAFile => format!("'{name}' is not a regular file (archive a folder first)"),
            Self::Empty => format!("'{name}' is empty"),
            Self::TooLarge { limit } => {
                format!("'{name}' is larger than {} MB", limit.div_ceil(1024 * 1024))
            }
            Self::Unreadable => {
                format!("'{name}' could not be read (or changed while it was read)")
            }
            Self::TurnId => {
                format!("'{name}' holds a goatTurn value and is not sent; remove the value first")
            }
            Self::Fence(rule) => format!("'{name}' is not sent: {rule}"),
        }
    }
}

/// An admitted file: its upload metadata, digest and the handle every byte is read from (at offset 0).
#[derive(Debug)]
pub struct AdmittedFile {
    pub name: String,
    pub kind: ChatAttachmentTypeKnown,
    pub mime_type: String,
    pub size_bytes: u64,
    /// SHA-256 of the bytes, lower-case hex.
    pub sha256: String,
    pub file: File,
    /// Whether only the home folder admitted it ([RootKind::Home]).
    pub from_home: bool,
}

impl AdmittedFile {
    /// The upload this file needs (the upload store checks it again).
    pub fn upload_request(&self) -> AttachmentUploadRequest {
        let image = match self.mime_type.as_str() {
            "image/gif" => Some(AttachmentImageMimeType::Gif),
            "image/jpeg" => Some(AttachmentImageMimeType::Jpeg),
            "image/png" => Some(AttachmentImageMimeType::Png),
            "image/webp" => Some(AttachmentImageMimeType::Webp),
            _ => None,
        };
        match (self.kind, image) {
            (ChatAttachmentTypeKnown::Image, Some(mime_type)) => AttachmentUploadRequest::Image {
                name: self.name.clone(),
                mime_type,
                size_bytes: self.size_bytes,
            },
            _ => AttachmentUploadRequest::File {
                name: self.name.clone(),
                mime_type: self.mime_type.clone(),
                size_bytes: self.size_bytes,
            },
        }
    }
}

/// `\\?\C:\x` -> `C:\x`, `\\?\UNC\server\share` -> `\\server\share`; anything else unchanged.
/// Pure, so it is tested on every platform; no verbatim prefix reaches a name, message or peer.
pub fn strip_verbatim(path: &str) -> String {
    if let Some(rest) = path.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{rest}");
    }
    if let Some(rest) = path.strip_prefix(r"\\?\") {
        let b = rest.as_bytes();
        if b.len() >= 2 && b[0].is_ascii_alphabetic() && b[1] == b':' {
            return rest.to_owned();
        }
    }
    path.to_owned()
}

fn simplify(path: PathBuf) -> PathBuf {
    if cfg!(windows) {
        PathBuf::from(strip_verbatim(&path.to_string_lossy()))
    } else {
        path
    }
}

/// Whether a path (its components, any order of roots and names) looks like a secret or credential
/// store. Delegates to the shared canonical policy in [`crate::files::policy::is_secret_path_strict`].
pub fn is_secret_path(path: &Path) -> bool {
    crate::files::policy::is_secret_path_strict(path)
}

/// Entries the host keeps at the top of a thread folder (thread store, assets, checkpoints, uploads,
/// terminal); a name starting with `goat.` is the log or one of its sealed segments.
const HOST_OWNED_ENTRIES: &[&str] = &[
    "card.json",
    "assets.json",
    "uploads.json",
    "uploads",
    "checkpoints",
    "terminal-sessions.json",
    "store.lock",
];

/// Whether the first name below a thread folder is the host's own state: listed above, the log
/// (`goat.jsonl`, `goat.<n>.jsonl.zst`), or any dot name (the host's temp files and markers).
/// Compared lower-case on every platform (stricter than the file system on Linux).
pub fn is_host_owned_entry(first: &OsStr) -> bool {
    let name = first.to_string_lossy().to_lowercase();
    // Windows opens `card.json.` and `card.json ` as `card.json`.
    let name = name.trim_end_matches(['.', ' ']);
    name.is_empty()
        || first.to_string_lossy().starts_with('.')
        || name.starts_with("goat.")
        || HOST_OWNED_ENTRIES.contains(&name)
}

/// Whether a path below the home folder is not a document of the person: any hidden name on the way,
/// or application data (`~/Library` except iCloud Drive, `AppData`).
fn is_private_home_entry(rest: &[std::ffi::OsString]) -> bool {
    let names: Vec<String> = rest
        .iter()
        .map(|name| name.to_string_lossy().to_lowercase())
        .collect();
    let icloud = ["library", "mobile documents", "com~apple~clouddocs"];
    names.iter().any(|name| name.starts_with('.'))
        || names.first().is_some_and(|first| first == "appdata")
        || (names.first().is_some_and(|first| first == "library")
            && !names.iter().map(String::as_str).take(3).eq(icloud))
}

/// [open_below], and in the home folder only a document of the person. Checked on the path as given
/// and again on the opened file's real one: a file system may take other spellings of a name (a
/// Windows short name, a trailing dot, Unicode case folding).
fn open_checked(
    root: &HeldRoot,
    rest: &[std::ffi::OsString],
    target: &Path,
) -> Result<File, AdmitError> {
    let Some(except) = &root.home_except else {
        return open_below(root, rest);
    };
    if is_private_home_entry(rest) || except.iter().any(|dir| inside(target, dir)) {
        return Err(AdmitError::Outside);
    }
    let file = open_below(root, rest)?;
    let real = real_of(target).ok_or(AdmitError::Unreadable)?;
    let private = below(&real, &root.real).is_none_or(|rest| is_private_home_entry(&rest))
        || except
            .iter()
            .any(|dir| real.ancestors().any(|folder| same_folder(folder, dir)));
    if private {
        return Err(AdmitError::Outside);
    }
    // A second name of a file says nothing about where its first one is: a private file, or one of
    // GOAT's own, may lie behind it. Read from the open file, so no swap comes in between.
    if super::link_count::link_count(&file).map_err(|_| AdmitError::Unreadable)? > 1 {
        return Err(AdmitError::Symlink);
    }
    Ok(file)
}

#[cfg(unix)]
fn same_folder(a: &Path, b: &Path) -> bool {
    use std::os::unix::fs::MetadataExt;
    match (std::fs::metadata(a), std::fs::metadata(b)) {
        (Ok(a), Ok(b)) => (a.dev(), a.ino()) == (b.dev(), b.ino()),
        _ => false,
    }
}

#[cfg(not(unix))]
fn same_folder(a: &Path, b: &Path) -> bool {
    below(a, b).is_some_and(|rest| rest.is_empty())
}

fn components_eq(a: &OsStr, b: &OsStr) -> bool {
    if cfg!(any(target_os = "macos", windows)) {
        a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
    } else {
        a == b
    }
}

/// Whether two path prefixes name the same drive or share: `\\?\C:` is `C:`, and `\\?\UNC\srv\share` is
/// `\\srv\share`. canonicalize answers the verbatim form.
fn prefix_eq(a: PrefixComponent<'_>, b: PrefixComponent<'_>) -> bool {
    match (a.kind(), b.kind()) {
        (Prefix::Disk(a) | Prefix::VerbatimDisk(a), Prefix::Disk(b) | Prefix::VerbatimDisk(b)) => {
            a.eq_ignore_ascii_case(&b)
        }
        (
            Prefix::UNC(a, a_share) | Prefix::VerbatimUNC(a, a_share),
            Prefix::UNC(b, b_share) | Prefix::VerbatimUNC(b, b_share),
        ) => components_eq(a, b) && components_eq(a_share, b_share),
        _ => components_eq(a.as_os_str(), b.as_os_str()),
    }
}

/// `path` below `root` as its remaining normal components (same comparison as the file system).
fn below(path: &Path, root: &Path) -> Option<Vec<std::ffi::OsString>> {
    let mut p = path.components();
    for r in root.components() {
        match (r, p.next()?) {
            (Component::Normal(a), Component::Normal(b)) => {
                if !components_eq(a, b) {
                    return None;
                }
            }
            (Component::Prefix(a), Component::Prefix(b)) => {
                if !prefix_eq(a, b) {
                    return None;
                }
            }
            (Component::RootDir, Component::RootDir) => {}
            _ => return None,
        }
    }
    p.map(|c| match c {
        Component::Normal(s) => Some(s.to_os_string()),
        _ => None,
    })
    .collect()
}

fn inside(path: &Path, root: &Path) -> bool {
    below(path, root).is_some()
}

/// Too broad to count as a workspace: a filesystem or drive root, the home folder or one of its
/// ancestors, or a raw temp directory.
fn too_broad(real: &Path, policy: &BoundaryPolicy<'_>) -> bool {
    real.parent().is_none()
        || policy.home.is_some_and(|home| inside(home, real))
        || policy
            .temp_roots
            .iter()
            .any(|temp| below(real, temp).is_some_and(|rest| rest.is_empty()))
}

fn in_goat_data(real: &Path, policy: &BoundaryPolicy<'_>) -> bool {
    policy.data_dirs.iter().any(|d| inside(real, d))
        && !policy.managed_worktrees.iter().any(|w| inside(real, w))
}

fn real_of(path: &Path) -> Option<PathBuf> {
    std::fs::canonicalize(path).ok().map(simplify)
}

impl Roots {
    /// Resolves, checks and holds each candidate once. A candidate that does not exist, resolves
    /// somewhere it may not be, or cannot be held is dropped (fail closed).
    pub fn hold(candidates: &[RootCandidate], policy: &BoundaryPolicy<'_>) -> Self {
        let mut held = Vec::new();
        for candidate in candidates {
            let Some(real) = real_of(&candidate.path) else {
                continue;
            };
            let allowed = match &candidate.kind {
                RootKind::Workspace => {
                    !too_broad(&real, policy)
                        && !is_secret_path(&real)
                        && !in_goat_data(&real, policy)
                }
                RootKind::Owned { parent } => {
                    real_of(parent).is_some_and(|parent| inside(&real, &parent) && real != parent)
                }
                RootKind::Home => policy.home.is_some_and(|home| home == real),
                // Its real location is `<real threads>/<its own name>`, byte for byte (the host
                // creates it with the id's exact spelling): a thread folder that is a link, even to
                // a sibling thread's folder spelled in another case, is dropped.
                RootKind::ThreadFolder { threads } => {
                    let own = candidate.path.file_name();
                    real_of(threads)
                        .and_then(|threads| below(&real, &threads))
                        .is_some_and(|rest| match (rest.as_slice(), own) {
                            ([name], Some(own)) => name.as_os_str() == own,
                            _ => false,
                        })
                }
            };
            if !allowed {
                continue;
            }
            let thread_folder = matches!(candidate.kind, RootKind::ThreadFolder { .. });
            let home_except =
                matches!(candidate.kind, RootKind::Home).then(|| policy.data_dirs.to_vec());
            let workspace = matches!(candidate.kind, RootKind::Workspace);
            #[cfg(unix)]
            {
                // Walks the checked real path from `/` without following any link: a root (or an
                // ancestor) swapped for a link since it was resolved fails here.
                let Ok(fd) = crate::files::anchored::open_root(&real) else {
                    continue;
                };
                held.push(HeldRoot {
                    lexical: candidate.path.clone(),
                    real,
                    thread_folder,
                    home_except,
                    workspace,
                    guarded: Guarded::No,
                    fd,
                });
            }
            #[cfg(not(unix))]
            held.push(HeldRoot {
                lexical: candidate.path.clone(),
                real,
                thread_folder,
                home_except,
                workspace,
                guarded: Guarded::No,
            });
        }
        Self { held }
    }

    /// The same roots for a sender behind the Vault fence. The fence's guard then opens every file, except in the thread's
    /// own folder, which the sender can read itself and whose host files are never sent.
    pub fn behind_fence(mut self, files: &FencedFiles) -> Self {
        for root in self.held.iter_mut().filter(|root| !root.thread_folder) {
            root.guarded = match files.work_folder(&root.real) {
                Ok(folder) => Guarded::By(Box::new(folder)),
                Err(refusal) => {
                    Guarded::Refused(FenceRule::of(&refusal).unwrap_or(FenceRule::NotChecked))
                }
            };
        }
        self
    }

    /// Whether no root survived.
    pub fn is_empty(&self) -> bool {
        self.held.is_empty()
    }
}

/// The file name the caller gave, for messages (never a full path).
pub fn display_name(raw: &str) -> String {
    let name = raw
        .rsplit(['/', '\\'])
        .find(|s| !s.is_empty())
        .unwrap_or(raw);
    goat2_contracts::text::clamp_chars(name, 120)
}

fn is_unc_or_network_raw(raw: &str) -> bool {
    let trimmed = raw.trim();
    trimmed.starts_with("\\\\")
        || trimmed.starts_with("//")
        || trimmed.starts_with("\\/")
        || trimmed.starts_with("/\\")
}

fn is_macos_ephemeral_drag_temp(raw: &str) -> bool {
    let lower = raw.replace('\\', "/").to_ascii_lowercase();
    lower.contains("/temporaryitems/nsird_")
        || (lower.contains("/var/folders/") && lower.contains("/t/temporaryitems"))
}

fn lexical_ok(path: &Path, raw: &str) -> bool {
    path.is_absolute()
        && !is_unc_or_network_raw(&strip_verbatim(raw))
        && !raw.chars().any(char::is_control)
        && !path
            .components()
            .any(|c| matches!(c, Component::CurDir | Component::ParentDir))
}

/// MIME type for a file name; images only when the bytes agree.
fn mime_for(name: &str, head: &[u8]) -> (ChatAttachmentTypeKnown, String) {
    let ext = Path::new(name)
        .extension()
        .and_then(OsStr::to_str)
        .unwrap_or("")
        .to_ascii_lowercase();
    let by_ext = match ext.as_str() {
        "txt" | "log" | "out" => "text/plain",
        "md" | "markdown" => "text/markdown",
        "json" | "jsonl" | "ndjson" => "application/json",
        "csv" => "text/csv",
        "yaml" | "yml" => "application/yaml",
        "toml" => "application/toml",
        "xml" => "application/xml",
        "patch" | "diff" => "text/x-diff",
        "zip" => "application/zip",
        "tar" => "application/x-tar",
        "gz" | "tgz" => "application/gzip",
        "zst" => "application/zstd",
        "xz" => "application/x-xz",
        "bundle" => "application/x-git-bundle",
        // A phone offers the apps that open a document by this type.
        "docx" => "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        "xlsx" => "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet",
        "pptx" => "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        "doc" => "application/msword",
        "xls" => "application/vnd.ms-excel",
        "ppt" => "application/vnd.ms-powerpoint",
        "hwp" => "application/x-hwp",
        "hwpx" => "application/hwp+zip",
        _ => super::content_type_for_path(Path::new(name)),
    };
    let image_ext = matches!(
        by_ext,
        "image/png" | "image/jpeg" | "image/gif" | "image/webp"
    );
    match super::sniff_media_mime(head) {
        Some(sniffed) if image_ext && sniffed == by_ext => {
            (ChatAttachmentTypeKnown::Image, sniffed.to_owned())
        }
        // Image name, other bytes: sent as a file of its sniffed type (or untyped).
        _ if image_ext => (
            ChatAttachmentTypeKnown::File,
            "application/octet-stream".to_owned(),
        ),
        _ => (ChatAttachmentTypeKnown::File, by_ext.to_owned()),
    }
}

/// Admits `raw` against `roots`: the opened handle, its metadata and digest. `max_bytes` replaces
/// the attachment caps (artifacts); `None` uses 10 MB for an image and 50 MB for a file.
pub fn admit(raw: &str, roots: &Roots, max_bytes: Option<u64>) -> Result<AdmittedFile, AdmitError> {
    let path = Path::new(raw);
    if !lexical_ok(path, raw) {
        return Err(AdmitError::Invalid);
    }
    let path = simplify(path.to_path_buf());
    let (root, rest) = roots
        .held
        .iter()
        .find_map(|root| {
            below(&path, &root.lexical)
                .or_else(|| below(&path, &root.real))
                .map(|rest| (root, rest))
        })
        .ok_or(AdmitError::Outside)?;
    if rest.is_empty() {
        return Err(AdmitError::NotAFile);
    }
    // On Windows a device name (NUL.txt, con) opens the device, never a file to attach.
    if cfg!(windows)
        && rest.iter().any(|segment| {
            goat2_thread_store::is_windows_reserved_device_name(&segment.to_string_lossy())
        })
    {
        return Err(AdmitError::NotAFile);
    }
    let relative: PathBuf = rest.iter().collect();
    let canonical_target = simplify(root.real.join(&relative));
    if is_secret_path(&relative) || is_secret_path(&canonical_target) {
        return Err(AdmitError::Secret);
    }
    if root.thread_folder && rest.first().is_some_and(|first| is_host_owned_entry(first)) {
        return Err(AdmitError::HostFile);
    }
    let mut file = open_checked(root, &rest, &canonical_target)?;
    let meta = file.metadata().map_err(|_| AdmitError::Unreadable)?;
    if !meta.is_file() {
        return Err(AdmitError::NotAFile);
    }
    let size = meta.len();
    if size == 0 {
        return Err(AdmitError::Empty);
    }
    let name = rest
        .last()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or(AdmitError::NotAFile)?;
    let mut head = [0u8; 32];
    let got = read_up_to(&mut file, &mut head)?;
    let (kind, mime_type) = mime_for(&name, &head[..got]);
    let limit = max_bytes.unwrap_or(match kind {
        ChatAttachmentTypeKnown::Image => ATTACHMENT_IMAGE_MAX_BYTES,
        _ => ATTACHMENT_FILE_MAX_BYTES,
    });
    if size > limit {
        return Err(AdmitError::TooLarge { limit });
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmitError::Unreadable)?;
    let mut hasher = Sha256::new();
    let mut turn_ids = GoatTurnScan::default();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|_| AdmitError::Unreadable)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > size {
            return Err(AdmitError::Unreadable);
        }
        hasher.update(&buf[..n]);
        turn_ids.read(&buf[..n]);
    }
    if total != size {
        return Err(AdmitError::Unreadable);
    }
    if turn_ids.found() {
        return Err(AdmitError::TurnId);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmitError::Unreadable)?;
    let sha256 = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(AdmittedFile {
        name: goat2_contracts::text::clamp_chars(&name, 255),
        kind,
        mime_type,
        size_bytes: size,
        sha256,
        file,
        from_home: root.home_except.is_some(),
    })
}

/// Admits `raw` against `roots` with optional **local-only** direct-path passthrough for oversized
/// files (`> standard upload cap` and `<= DIRECT_PATH_PASSTHROUGH_MAX_BYTES`).
///
/// Enforces EVERY security invariant before branching:
/// - rejects relative paths, traversal, control chars, UNC/network paths, and macOS `NSIRD_*`
///   ephemeral drag-temp paths;
/// - rejects symlinks/reparse points, host-owned thread state, non-regular/empty files, Windows
///   reserved device names, and secret/credential paths (checked on both relative and canonical
///   target path);
/// - branches on `size > limit` **before** hashing so 1 GiB local passthroughs never block on
///   synchronous SHA-256;
/// - refuses passthrough on [`AttachmentTargetLocality::Remote`] (returns `TooLarge`).
pub fn admit_or_passthrough_local(
    raw: &str,
    roots: &Roots,
    locality: AttachmentTargetLocality,
    max_bytes: Option<u64>,
) -> Result<AdmitOutcome, AdmitError> {
    let path = Path::new(raw);
    if !lexical_ok(path, raw) || is_macos_ephemeral_drag_temp(raw) {
        return Err(AdmitError::Invalid);
    }
    let path = simplify(path.to_path_buf());
    let (root, rest) = roots
        .held
        .iter()
        .find_map(|root| {
            below(&path, &root.lexical)
                .or_else(|| below(&path, &root.real))
                .map(|rest| (root, rest))
        })
        .ok_or(AdmitError::Outside)?;
    if rest.is_empty() {
        return Err(AdmitError::NotAFile);
    }
    if cfg!(windows)
        && rest.iter().any(|segment| {
            goat2_thread_store::is_windows_reserved_device_name(&segment.to_string_lossy())
        })
    {
        return Err(AdmitError::NotAFile);
    }
    let relative: PathBuf = rest.iter().collect();
    let canonical_target = simplify(root.real.join(&relative));
    if is_secret_path(&relative) || is_secret_path(&canonical_target) {
        return Err(AdmitError::Secret);
    }
    if root.thread_folder && rest.first().is_some_and(|first| is_host_owned_entry(first)) {
        return Err(AdmitError::HostFile);
    }
    let mut file = open_checked(root, &rest, &canonical_target)?;
    let meta = file.metadata().map_err(|_| AdmitError::Unreadable)?;
    if !meta.is_file() {
        return Err(AdmitError::NotAFile);
    }
    let size = meta.len();
    if size == 0 {
        return Err(AdmitError::Empty);
    }
    let name = rest
        .last()
        .map(|n| n.to_string_lossy().into_owned())
        .ok_or(AdmitError::NotAFile)?;
    let mut head = [0u8; 32];
    let got = read_up_to(&mut file, &mut head)?;
    let (kind, mime_type) = mime_for(&name, &head[..got]);
    let limit = max_bytes.unwrap_or(match kind {
        ChatAttachmentTypeKnown::Image => ATTACHMENT_IMAGE_MAX_BYTES,
        _ => ATTACHMENT_FILE_MAX_BYTES,
    });
    if size > limit {
        if locality != AttachmentTargetLocality::LocalOnly {
            return Err(AdmitError::TooLarge { limit });
        }
        if size > DIRECT_PATH_PASSTHROUGH_MAX_BYTES {
            return Err(AdmitError::TooLarge {
                limit: DIRECT_PATH_PASSTHROUGH_MAX_BYTES,
            });
        }
        return Ok(AdmitOutcome::DirectPathPassthrough(DirectPathReference {
            path: canonical_target,
            name: goat2_contracts::text::clamp_chars(&name, 255),
            kind,
            mime_type,
            size_bytes: size,
        }));
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmitError::Unreadable)?;
    let mut hasher = Sha256::new();
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0u64;
    loop {
        let n = file.read(&mut buf).map_err(|_| AdmitError::Unreadable)?;
        if n == 0 {
            break;
        }
        total += n as u64;
        if total > size {
            return Err(AdmitError::Unreadable);
        }
        hasher.update(&buf[..n]);
    }
    if total != size {
        return Err(AdmitError::Unreadable);
    }
    file.seek(SeekFrom::Start(0))
        .map_err(|_| AdmitError::Unreadable)?;
    let sha256 = hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect();
    Ok(AdmitOutcome::Inline(AdmittedFile {
        name: goat2_contracts::text::clamp_chars(&name, 255),
        kind,
        mime_type,
        size_bytes: size,
        sha256,
        file,
        from_home: root.home_except.is_some(),
    }))
}

fn read_up_to(file: &mut File, buf: &mut [u8]) -> Result<usize, AdmitError> {
    let mut filled = 0;
    while filled < buf.len() {
        match file.read(&mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => {}
            Err(_) => return Err(AdmitError::Unreadable),
        }
    }
    Ok(filled)
}

fn open_below(root: &HeldRoot, rest: &[std::ffi::OsString]) -> Result<File, AdmitError> {
    let folder = match &root.guarded {
        Guarded::No => return open_unguarded(root, rest),
        Guarded::Refused(rule) => return Err(AdmitError::Fence(*rule)),
        Guarded::By(folder) => folder,
    };
    let relative: PathBuf = rest.iter().collect();
    folder.read(&relative).map_err(|refusal| match refusal {
        // Said as for every sender, because no link is followed here.
        FolderRefusal::Link => AdmitError::Symlink,
        FolderRefusal::Missing | FolderRefusal::NotAFolder => AdmitError::NotFound,
        FolderRefusal::NotAFile => AdmitError::NotAFile,
        refusal => FenceRule::of(&refusal).map_or(AdmitError::Unreadable, AdmitError::Fence),
    })
}

#[cfg(unix)]
fn open_unguarded(root: &HeldRoot, rest: &[std::ffi::OsString]) -> Result<File, AdmitError> {
    use crate::files::anchored::{self, EntryKind};
    use std::os::fd::OwnedFd;
    let refusal = |dir: &OwnedFd, segment: &OsStr, error: std::io::Error| match anchored::kind_at(
        dir, segment,
    ) {
        Ok(EntryKind::Symlink) => AdmitError::Symlink,
        Ok(EntryKind::File | EntryKind::Other) if error.raw_os_error() == Some(libc::ENOTDIR) => {
            AdmitError::NotFound
        }
        Ok(_) => AdmitError::Unreadable,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => AdmitError::NotFound,
        Err(_) => AdmitError::Unreadable,
    };
    let (last, dirs) = rest.split_last().ok_or(AdmitError::NotAFile)?;
    let mut owned: Option<OwnedFd> = None;
    for segment in dirs {
        let dir = owned.as_ref().unwrap_or(&root.fd);
        match anchored::open_dir_at(dir, segment) {
            Ok(next) => owned = Some(next),
            Err(error) => return Err(refusal(dir, segment, error)),
        }
    }
    let dir = owned.as_ref().unwrap_or(&root.fd);
    anchored::open_file_at(dir, last).map_err(|error| refusal(dir, last, error))
}

#[cfg(windows)]
fn open_unguarded(root: &HeldRoot, rest: &[std::ffi::OsString]) -> Result<File, AdmitError> {
    use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
    const FILE_FLAG_OPEN_REPARSE_POINT: u32 = 0x0020_0000;
    const FILE_FLAG_BACKUP_SEMANTICS: u32 = 0x0200_0000;
    const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x0400;
    let path: PathBuf = std::iter::once(root.real.clone().into_os_string())
        .chain(rest.iter().cloned())
        .collect();
    let file = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(FILE_FLAG_OPEN_REPARSE_POINT | FILE_FLAG_BACKUP_SEMANTICS)
        .open(&path)
        .map_err(|e| match e.kind() {
            std::io::ErrorKind::NotFound => AdmitError::NotFound,
            _ => AdmitError::Unreadable,
        })?;
    let meta = file.metadata().map_err(|_| AdmitError::Unreadable)?;
    if meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0 {
        return Err(AdmitError::Symlink);
    }
    // Whatever was opened, its real location decides: a junction or link anywhere on the way that
    // leads out of the root is refused, whenever it was swapped in.
    let real = PathBuf::from(strip_verbatim(
        &opened_path(&file)
            .map_err(|_| AdmitError::Unreadable)?
            .to_string_lossy(),
    ));
    let Some(below_root) = below(&real, &root.real) else {
        return Err(AdmitError::Outside);
    };
    if is_secret_path(&real) {
        return Err(AdmitError::Secret);
    }
    // A junction, short name or trailing dot that reaches the host's own state by another spelling.
    if root.thread_folder
        && below_root
            .first()
            .is_none_or(|first| is_host_owned_entry(first))
    {
        return Err(AdmitError::HostFile);
    }
    Ok(file)
}

#[cfg(windows)]
fn opened_path(file: &File) -> std::io::Result<PathBuf> {
    use std::os::windows::{ffi::OsStringExt, io::AsRawHandle};
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFinalPathNameByHandleW(
            handle: *mut std::ffi::c_void,
            path: *mut u16,
            len: u32,
            flags: u32,
        ) -> u32;
    }
    let handle = file.as_raw_handle();
    // SAFETY: the valid file handle is held throughout both calls; a null buffer requests length.
    let needed = unsafe { GetFinalPathNameByHandleW(handle, std::ptr::null_mut(), 0, 0) };
    if needed == 0 || needed > 32768 {
        return Err(std::io::Error::last_os_error());
    }
    let mut buffer = vec![0u16; needed as usize];
    // SAFETY: buffer holds the reported number of writable UTF-16 code units.
    let written = unsafe { GetFinalPathNameByHandleW(handle, buffer.as_mut_ptr(), needed, 0) };
    if written == 0 || written >= needed {
        return Err(std::io::Error::last_os_error());
    }
    Ok(std::ffi::OsString::from_wide(&buffer[..written as usize]).into())
}

#[cfg(not(any(unix, windows)))]
fn open_unguarded(_root: &HeldRoot, _rest: &[std::ffi::OsString]) -> Result<File, AdmitError> {
    Err(AdmitError::Unreadable)
}

#[cfg(test)]
#[path = "agent_files_tests.rs"]
mod tests;

#[cfg(all(test, unix))]
#[path = "agent_files_fenced_tests.rs"]
mod fenced_tests;
